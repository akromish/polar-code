use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use gpui::{App, Asset, RenderImage, Rgba, SharedString};
use mermaid_rs_renderer::{
    LayoutConfig, ParseOutput, Theme, compute_layout, parse_mermaid, render_svg,
};

use crate::theme;

const LANGUAGE: &str = "mermaid";
const UNNAMED: [&str; 7] = [
    "flowchart ",
    "graph ",
    "sequenceDiagram",
    "stateDiagram",
    "classDiagram",
    "erDiagram",
    "gantt",
];
const FLOWCHARTS: [&str; 2] = ["flowchart", "graph"];
const LONGEST: usize = 20_000;
const FONTS: &str = "Helvetica Neue, Arial, Liberation Sans, DejaVu Sans, sans-serif";
const FONT_SIZE: f32 = 13.;
const NODE_SPACING: f32 = 36.;
const RANK_SPACING: f32 = 36.;
const NODE_PADDING: (f32, f32) = (16., 9.);
const LARGEST_SIDE: f32 = 8192.;
const LARGEST_AREA: f32 = 24_000_000.;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Inks {
    is_dark: bool,
    ground: String,
    node: String,
    border: String,
    line: String,
    text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Diagram {
    source: SharedString,
    inks: Inks,
    sharpness: u8,
}

#[derive(Debug, Clone)]
pub struct Drawn {
    pub image: Arc<RenderImage>,
    pub size: (f32, f32),
}

pub fn source_of(language: Option<&str>, code: &str) -> Option<String> {
    let first = code.lines().map(str::trim).find(|line| !line.is_empty())?;
    let is_diagram = match language {
        Some(language) => language.eq_ignore_ascii_case(LANGUAGE),
        None => UNNAMED.iter().any(|header| first.starts_with(header)),
    };
    if !is_diagram || code.len() > LONGEST {
        return None;
    }
    let source = match FLOWCHARTS.iter().any(|header| first.starts_with(header)) {
        true => code.replace("**", ""),
        false => code.to_owned(),
    };
    read(&source).map(|_| source)
}

fn read(source: &str) -> Option<ParseOutput> {
    catch_unwind(|| parse_mermaid(source).ok()).ok().flatten()
}

fn drawing(source: &str, inks: &Inks) -> Option<String> {
    let parsed = read(source)?;
    let (theme, config) = (inks.theme(), layout_config());
    let svg = catch_unwind(AssertUnwindSafe(|| {
        let layout = compute_layout(&parsed.graph, &theme, &config);
        render_svg(&layout, &theme, &config)
    }));
    svg.ok().filter(|svg| !loads_something(svg))
}

fn loads_something(svg: &str) -> bool {
    let svg = svg.to_ascii_lowercase();
    ["<image", "<feimage", "<!entity", "@import"]
        .iter()
        .any(|part| svg.contains(part))
}

fn layout_config() -> LayoutConfig {
    LayoutConfig {
        node_spacing: NODE_SPACING,
        rank_spacing: RANK_SPACING,
        node_padding_x: NODE_PADDING.0,
        node_padding_y: NODE_PADDING.1,
        ..LayoutConfig::default()
    }
}

fn hex(color: Rgba) -> String {
    let channel = |value: f32| (value.clamp(0., 1.) * 255.).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        channel(color.r),
        channel(color.g),
        channel(color.b)
    )
}

impl Inks {
    fn in_use() -> Self {
        Self {
            is_dark: theme::scheme() == theme::Scheme::Dark,
            ground: hex(theme::surface()),
            node: hex(theme::button()),
            border: hex(theme::muted()),
            line: hex(theme::muted()),
            text: hex(theme::text()),
        }
    }

    fn theme(&self) -> Theme {
        let base = match self.is_dark {
            true => Theme::dark(),
            false => Theme::modern(),
        };
        let Self {
            ground,
            node,
            border,
            line,
            text,
            ..
        } = self.clone();
        Theme {
            font_family: FONTS.to_owned(),
            font_size: FONT_SIZE,
            primary_color: node.clone(),
            primary_text_color: text.clone(),
            primary_border_color: border.clone(),
            line_color: line.clone(),
            edge_label_background: ground.clone(),
            cluster_background: ground.clone(),
            cluster_border: border.clone(),
            background: ground.clone(),
            sequence_actor_fill: node.clone(),
            sequence_actor_border: border.clone(),
            sequence_actor_line: line,
            sequence_note_fill: node.clone(),
            sequence_note_border: border.clone(),
            sequence_activation_fill: node,
            sequence_activation_border: border,
            text_color: text.clone(),
            pie_title_text_color: text.clone(),
            pie_legend_text_color: text,
            ..base
        }
    }
}

impl Diagram {
    pub fn new(source: impl Into<SharedString>) -> Self {
        Self {
            source: source.into(),
            inks: Inks::in_use(),
            sharpness: 2,
        }
    }

    pub fn sharper(&self) -> Self {
        Self {
            sharpness: 2 * self.sharpness,
            ..self.clone()
        }
    }

    fn scale(&self, (width, height): (f32, f32)) -> f32 {
        f32::from(self.sharpness)
            .min(LARGEST_SIDE / width.max(height).max(1.))
            .min((LARGEST_AREA / (width * height).max(1.)).sqrt())
    }
}

pub enum DrawDiagram {}

impl Asset for DrawDiagram {
    type Source = Diagram;
    type Output = Option<Drawn>;

    fn load(
        diagram: Diagram,
        cx: &mut App,
    ) -> impl Future<Output = Option<Drawn>> + Send + 'static {
        let renderer = cx.svg_renderer();
        async move {
            let svg = drawing(&diagram.source, &diagram.inks)?;
            let size = size_of(&svg)?;
            let image = renderer
                .render_single_frame(svg.as_bytes(), diagram.scale(size))
                .ok()?;
            Some(Drawn { image, size })
        }
    }
}

fn size_of(svg: &str) -> Option<(f32, f32)> {
    let tag = &svg[svg.find("<svg")?..];
    let tag = &tag[..tag.find('>')?];
    let after = |name: &str| {
        let value = &tag[tag.find(name)? + name.len()..];
        let number = value[..value.find('"')?].trim_end_matches("px");
        number.parse::<f32>().ok().filter(|side| *side >= 1.)
    };
    Some((after(" width=\"")?, after(" height=\"")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FLOW: &str = "flowchart TD\n    A[Started] --> B{Twice?}\n    B -->|Yes| C[NO_OP]\n    B -->|No| D[Go on]\n";

    #[test]
    fn a_flowchart_is_known_by_its_language_or_its_first_word() {
        assert!(source_of(Some("mermaid"), FLOW).is_some());
        assert!(source_of(None, FLOW).is_some());
        assert!(source_of(None, &format!("\n{FLOW}")).is_some());
        assert_eq!(source_of(Some("rust"), FLOW), None);
        assert_eq!(source_of(None, "let graph = 1;"), None);
        assert_eq!(source_of(Some("mermaid"), "these are only words"), None);
        assert_eq!(source_of(Some("mermaid"), ""), None);
    }

    #[test]
    fn a_name_in_bold_is_the_same_node() {
        let source = source_of(Some("mermaid"), &format!("{FLOW}    D --> **C**\n")).unwrap();
        assert!(source.ends_with("D --> C\n"));
        let graph = read(&source).unwrap().graph;
        assert_eq!(graph.nodes.len(), 4);
    }

    #[test]
    fn it_is_drawn_in_the_colors_of_the_palette() {
        for scheme in [theme::Scheme::Dark, theme::Scheme::Light] {
            theme::set_scheme(scheme);
            let inks = Inks::in_use();
            let svg = drawing(FLOW, &inks).unwrap();
            assert!(svg.contains(&inks.text) && svg.contains(&inks.node));
            let (width, height) = size_of(&svg).unwrap();
            assert!(width > 50. && height > width, "{width} by {height}");
        }
    }

    #[test]
    fn a_label_cannot_make_the_picture_load_anything() {
        let hostile = "flowchart TD\n    A[\"<image href='file:///etc/passwd'/>\"] --> B\n    A@{ img: \"https://example.com/a.png\", label: \"x\" }\n    click B \"https://example.com\"\n";
        let svg = drawing(hostile, &Inks::in_use());
        assert!(svg.is_none_or(|svg| !svg.to_lowercase().contains("<image")));
        assert!(loads_something("<svg><Image href='a'/></svg>"));
    }

    #[test]
    fn a_large_picture_stays_small_enough_to_hold() {
        let diagram = Diagram::new(FLOW).sharper();
        assert_eq!(diagram.scale((400., 300.)), 4.);
        assert!(diagram.scale((400., 9000.)) < 1.);
        assert!(diagram.scale((4000., 4000.)) < 2.);
    }
}
