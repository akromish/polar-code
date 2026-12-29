use std::path::PathBuf;

use polar_core::{
    ChatState, HarnessId, HarnessRegistry, Publisher, Snapshot, ThreadId, ThreadMeta,
    ThreadRuntime, ThreadStore,
};
use polar_engine::{News, Watched};
use polar_remote::RemoteChat;
use proptest::prelude::*;

#[derive(Debug, Clone)]
enum Fate {
    Arrives,
    IsLost,
    ArrivesTwice,
    ComesAfterWatchingAgain,
}

fn fates() -> impl Strategy<Value = Vec<Fate>> {
    let fate = prop_oneof![
        6 => Just(Fate::Arrives),
        1 => Just(Fate::IsLost),
        2 => Just(Fate::ArrivesTwice),
        2 => Just(Fate::ComesAfterWatchingAgain),
    ];
    prop::collection::vec(fate, 1..40)
}

fn watch(revision: u64, state: &ChatState) -> RemoteChat {
    let watched = Watched {
        revision,
        snapshot: Snapshot::of(state),
        news: News::default(),
    };
    RemoteChat::new(
        "server",
        watched,
        HarnessRegistry::default(),
        PathBuf::from("/images"),
    )
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn a_change_that_got_lost_is_noticed_at_the_next_one(fates in fates()) {
        let dir = tempfile::tempdir().unwrap();
        let store = ThreadStore::open(dir.path()).unwrap();
        let harness = HarnessId::new("replay");
        let meta = ThreadMeta::new(ThreadId::generate(), "0", harness, dir.path().join("work"));
        let mut chat = ThreadRuntime::open(meta, store, None).unwrap();
        let mut publisher = Publisher::new(chat.state());
        let mut remote = watch(0, chat.state());
        let mut has_gap = false;

        for (revision, fate) in (1..).zip(fates) {
            let shown = remote.state().meta().title.clone();
            chat.rename(&revision.to_string());
            let news = News {
                patch: publisher.patch(chat.state(), &[]),
                ..News::default()
            };
            let times = match fate {
                Fate::IsLost => 0,
                Fate::Arrives => 1,
                Fate::ArrivesTwice => 2,
                Fate::ComesAfterWatchingAgain => {
                    remote = watch(revision, chat.state());
                    has_gap = false;
                    1
                }
            };
            has_gap |= times == 0;
            for _ in 0..times {
                prop_assert_eq!(remote.hear(revision, news.clone()).is_err(), has_gap);
            }
            let title = &remote.state().meta().title;
            match has_gap {
                true => prop_assert_eq!(title, &shown),
                false => prop_assert_eq!(title, &revision.to_string()),
            }
        }
    }
}
