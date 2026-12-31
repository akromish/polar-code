use std::time::Duration;

use polar_core::{HarnessId, Item, ItemKind, ThreadId, ThreadMeta};
use polar_harness_replay::ReplayHarness;

use super::*;
use crate::theme;
use crate::workspace::Dialog;

const REPLY: &str = "This is how a revision goes live:

```mermaid
flowchart TD
    A[UwtStarted] --> B[Fetch UWT record]
    B --> C[Create revision in DynamoDB]
    C --> D[Wait for completed and published floor map]
    D --> E{Duplicate?}
    E -->|Yes| F[NO_OP]
    E -->|No| G[Validate videos in S3]
    G --> H[Send ML trigger via SQS]
    H --> I[Wait for ML result]
    I -->|Failure| J[FAILED]
    I -->|Success| K[Request human review via Autoflow]
    K --> L[Wait for review verdict]
    L -->|Rejected| M[REJECTED]
    L -->|Approved| N[Copy output to public S3]
    N --> O[LIVE]
    O --> P[Notify Sparkle and SNS]
    M --> **P**
```

And this is who talks to whom:

```mermaid
sequenceDiagram
    App->>Queue: trigger
    Queue-->>App: result
```

```mermaid
this is no diagram
```
";

#[test]
fn a_flowchart_in_a_reply_is_drawn_and_opens_over_the_window() {
    const SIZE: (f32, f32) = (1100., 1500.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |store| {
        let id = ThreadId::generate();
        let harness = HarnessId::new(ReplayHarness::ID);
        let meta = ThreadMeta::new(id.clone(), "Diagrams", harness, "/tmp".into());
        store.save_meta(&meta).unwrap();
        let item = Item {
            id: "reply".into(),
            kind: ItemKind::AssistantMessage { text: REPLY.into() },
        };
        store.append_item(&id, &item).unwrap();
    });
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            let id = workspace.threads()[0].id.clone();
            workspace.select(id, window, cx);
        })
        .unwrap();
    for (scheme, name) in [
        (theme::Scheme::Light, "diagram-light.png"),
        (theme::Scheme::Dark, "diagram.png"),
    ] {
        app.cx.update(|cx| crate::ui::apply_theme(scheme, cx));
        app.save_snapshot(name, SIZE);
        app.save_snapshot(name, SIZE);
    }
    with_app_keys(&mut app);
    app.click(700., 500.);
    let window = app.window;
    let dialog = app.cx.update(|cx| window.read(cx).dialog());
    let Some(Dialog::Image(image)) = dialog else {
        panic!("a press on the diagram opens it");
    };
    assert_eq!(image.name, "diagram");
    app.save_snapshot("diagram-open.png", SIZE);
    app.save_snapshot("diagram-open.png", SIZE);
}
