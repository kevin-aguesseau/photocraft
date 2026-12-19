//! The box behind a toolbar tip of several lines. The framework paints a tooltip's surface only for a plain text; a
//! tip with a body of its own brings its surface, or its words stand bare over the toolbar and the image.

use craft::behavior::{Input, Metrics};
use craft::ui::contract::{Common, Component, Container, ContainerProps, Cx, Gap, Pad, Props, Role, Sizing};
use craft::ui::style::{ComponentStyle, StyleCx, SurfaceKind};
use egui::Response;

/// A tooltip's card: the popup surface round its lines, as wide as they are.
#[derive(Component, Props)]
#[component(container, unregistered)]
pub(super) struct TipCard {
    #[common]
    common: Common,
    #[container]
    props: ContainerProps,
}

#[derive(Clone, Debug, PartialEq, ComponentStyle)]
pub(super) struct TipCardStyle {
    #[style(metrics)]
    metrics: Metrics,
}

impl TipCard {
    pub(super) fn new() -> Self {
        let props = ContainerProps::new().surface(SurfaceKind::Popup).pad(Pad::Regular).sizing(Sizing::Content).body_gap(Gap::Tight);
        TipCard { common: Common::new(), props }
    }
}

impl Component for TipCard {
    const ROLE: Role = Role::TOOLTIP;
    const INPUT: Input = Input::Display;
    const PARTS: bool = false;
    const STOPS: bool = false;
    type Style = TipCardStyle;
    type Output = Response;

    fn style(_: &StyleCx<'_>, _: TipCardStyleKey) -> TipCardStyle {
        TipCardStyle { metrics: Metrics::new() }
    }

    fn finish(self, cx: Cx<'_, Self>) -> Response {
        cx.response.clone()
    }
}

impl Container for TipCard {}
