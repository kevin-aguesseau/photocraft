//! Drawing on the image to show the assistant what is meant. The marks lie over one document on
//! the canvas: they are no part of it, of its History or of its file.

use craft::behavior::cursor::{Cursor, PaintedCursor};
use craft::behavior::kurbo::Point;
use craft::behavior::value::CancelReason;
use craft::behavior::{CanvasView, Input, Metrics, PointerButton};
use craft::keymap::Mods;
use craft::ui::canvas::{CanvasTool, ToolAccess, ToolAction, ToolClaims, ToolContext, ToolKey, ToolPath, ToolPointer, canvas_space};
use craft::ui::contract::{Common, Component, Cx, MeasureCx, PaintUi, Props, Role, Show as _};
use craft::ui::primitives::{DataWidth, Draw};
use craft::ui::runtime::env::Label;
use craft::ui::style::{ComponentStyle, DataColor, StyleCx};
use egui::{Color32, Rect, Response, Vec2};
use photocraft_assistant::marks::MAX_MARKS;
use photocraft_assistant::{Ink, Mark};
use photocraft_doc::DocId;

use crate::PhotocraftApp;
use crate::canvas::document_display::CanvasHost;
use crate::canvas::tools::{FamilyTool, ToolScope};
use crate::state::Tool;

/// A line's width, as a share of the image's longer side.
const WIDTH: f64 = 0.006;
/// The thinnest a line shows, in points.
const THINNEST: f32 = 2.5;
/// How much wider the light line under each mark is, which keeps it visible on any picture.
const HALO: f32 = 2.0;
/// Closest two points of a line are kept, in points on screen.
const STEP: f64 = 2.0;

/// How wide marks are on an image whose longer side is `longer`.
pub(super) fn width(longer: f64) -> f64 {
    longer * WIDTH
}

/// What is drawn, and on what.
#[derive(Default)]
pub(crate) struct Sketch {
    /// The document and its size when the first mark was drawn.
    on: Option<(DocId, [u32; 2])>,
    marks: Vec<Mark>,
    pub ink: Ink,
    /// The tool that was picked when drawing began; picking another one ends it.
    drawing: Option<Tool>,
    /// A line is being drawn.
    open: bool,
}

impl Sketch {
    pub fn drawing(&self) -> bool {
        self.drawing.is_some()
    }

    /// What is drawn on `doc`.
    pub fn marks(&self, doc: DocId) -> &[Mark] {
        if self.on.is_some_and(|(on, _)| on == doc) { &self.marks } else { &[] }
    }

    pub fn clear(&mut self) {
        (self.marks, self.open) = (Vec::new(), false);
    }

    pub fn undo(&mut self) {
        self.marks.pop();
        self.open = false;
    }

    pub fn stop(&mut self) {
        (self.drawing, self.open) = (None, false);
    }

    fn begin(&mut self, at: [f64; 2]) -> bool {
        self.open = self.marks.len() < MAX_MARKS;
        if self.open {
            self.marks.push(Mark { ink: self.ink, points: vec![at] });
        }
        self.open
    }

    /// Carry the open line to `at`, leaving out points closer than `step`.
    fn extend(&mut self, at: [f64; 2], step: f64) {
        let Some(mark) = self.marks.last_mut().filter(|_| self.open) else { return };
        if mark.points.last().is_none_or(|p| (p[0] - at[0]).hypot(p[1] - at[1]) >= step) {
            mark.points.push(at);
        }
    }
}

fn now(app: &PhotocraftApp) -> Option<(DocId, [u32; 2])> {
    app.session.active().map(|st| (st.doc.id, [st.doc.size.width, st.doc.size.height]))
}

/// Whether the canvas takes marks now.
pub(crate) fn drawing(app: &PhotocraftApp) -> bool {
    app.assistant.sketch.drawing()
}

/// What is drawn on the open document.
pub(crate) fn marks(app: &PhotocraftApp) -> &[Mark] {
    now(app).map_or(&[], |(doc, _)| app.assistant.sketch.marks(doc))
}

/// Start drawing on the open document, or stop.
pub(crate) fn toggle(app: &mut PhotocraftApp) {
    let (on, tool) = (now(app), app.ui.tool);
    let sketch = &mut app.assistant.sketch;
    if sketch.drawing() {
        sketch.stop();
    } else if on.is_some() {
        if sketch.on != on {
            sketch.clear();
        }
        (sketch.on, sketch.drawing) = (on, Some(tool));
    }
}

/// Every frame: end drawing when the person turns to something else, and drop marks that no longer
/// lie where they were drawn. Whether something changed.
pub(super) fn follow(app: &mut PhotocraftApp) -> bool {
    let sketch = &app.assistant.sketch;
    let Some((doc, size)) = sketch.on else { return false };
    let shown = app.session.documents().iter().find(|st| st.doc.id == doc).map(|st| [st.doc.size.width, st.doc.size.height]);
    let elsewhere = now(app).map(|(id, _)| id) != Some(doc) || sketch.drawing.is_some_and(|t| t != app.ui.tool) || app.assistant.running();
    let ends = sketch.drawing() && elsewhere;
    let sketch = &mut app.assistant.sketch;
    if ends {
        sketch.stop();
    }
    if shown == Some(size) {
        return ends;
    }
    sketch.stop();
    sketch.clear();
    sketch.on = None;
    true
}

/// The canvas tool that draws, while drawing is on and `host` shows the document drawn on.
pub(crate) fn tool<'a>(scope: &'a ToolScope<'a>, host: CanvasHost) -> Option<FamilyTool<'a>> {
    scope.with_app(|app| drawing(app) && app.session.active_index() == Some(host.idx)).then(|| Box::new(Pencil { scope }) as FamilyTool<'a>)
}

struct Pencil<'a> {
    scope: &'a ToolScope<'a>,
}

impl Pencil<'_> {
    fn with<R>(&self, f: impl FnOnce(&mut Sketch) -> R) -> R {
        self.scope.with_app(|app| {
            app.assistant.changes += 1;
            f(&mut app.assistant.sketch)
        })
    }

    fn extend(&self, pointer: &ToolPointer, cx: &ToolContext<'_>) {
        if let Some(space) = cx.space() {
            let p = space.view.to_doc(pointer.pos);
            self.with(|s| s.extend([p.x, p.y], STEP / space.view.zoom.max(f64::EPSILON)));
        }
    }
}

impl CanvasTool for Pencil<'_> {
    fn takes(&self, button: PointerButton, _mods: Mods) -> bool {
        button == PointerButton::Primary
    }

    fn press(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) -> ToolAction {
        let Some(space) = cx.space() else { return ToolAction::Ignored };
        let p = space.view.to_doc(pointer.pos);
        if self.with(|s| s.begin([p.x, p.y])) { ToolAction::Claimed } else { ToolAction::Done }
    }

    fn drag(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) {
        self.extend(pointer, cx);
    }

    fn release(&mut self, pointer: &ToolPointer, cx: &mut ToolContext<'_>) {
        self.extend(pointer, cx);
        self.with(|s| s.open = false);
        cx.request_repaint();
    }

    fn cancel(&mut self, _: CancelReason, _: &mut ToolContext<'_>) {
        self.with(|s| {
            if s.open {
                s.undo()
            }
        });
    }

    fn claims(&self) -> ToolClaims {
        ToolClaims::NONE.deletes()
    }

    /// Delete takes the last line back; Escape or Enter ends drawing.
    fn key(&mut self, key: &ToolKey, _: &mut ToolContext<'_>) -> bool {
        match key {
            ToolKey::Delete { .. } => self.with(Sketch::undo),
            ToolKey::Cancel | ToolKey::Submit => self.with(Sketch::stop),
            _ => return false,
        }
        true
    }

    fn view_only(&self) -> bool {
        true
    }

    fn takes_every_move(&self) -> bool {
        true
    }

    /// The marks show through [`show`], also when nothing is being drawn.
    fn paint(&self, _: &Draw<'_>, _: &ToolContext<'_>) {}

    fn cursor(&self, _: &ToolContext<'_>) -> Cursor {
        Cursor::Painted(PaintedCursor::Crosshair)
    }

    fn access(&self, _: &ToolContext<'_>) -> Option<ToolAccess> {
        Some(ToolAccess::new(tl!("Draw on the image for the assistant")))
    }

    fn command_form(&self) -> ToolPath {
        ToolPath::Freehand("marks for the assistant belong to its message, not to the document")
    }
}

/// The marks over the image.
#[derive(Component, Props)]
#[component(canvas_control, content_painter, sample = Marks::sample)]
pub(crate) struct Marks<'a> {
    #[common]
    common: Common,
    marks: &'a [Mark],
    /// The width of a line, in document pixels.
    width: f64,
}

/// The style of the marks: their colours are what the person chose, not the theme's.
#[derive(Clone, Debug, PartialEq, ComponentStyle)]
#[non_exhaustive]
pub(crate) struct MarksStyle {
    #[style(metrics)]
    metrics: Metrics,
}

impl<'a> Marks<'a> {
    fn new(label: impl Into<Label>, marks: &'a [Mark], width: f64) -> Self {
        Marks { common: Common::new(), marks, width }.label(label)
    }

    fn sample() -> Self {
        static LINES: std::sync::LazyLock<[Mark; 1]> = std::sync::LazyLock::new(|| [Mark { ink: Ink::Red, points: vec![[10.0, 10.0], [60.0, 40.0]] }]);
        Marks::new("Drawn marks", &*LINES, 4.0)
    }
}

fn on_screen(view: &CanvasView, mark: &Mark) -> Vec<egui::Pos2> {
    let mut points: Vec<egui::Pos2> = mark.points.iter().map(|p| view.to_screen(Point::new(p[0], p[1]))).collect();
    // A click leaves a dot.
    if let [only] = points[..] {
        points.push(only + Vec2::splat(0.5));
    }
    points
}

impl Component for Marks<'_> {
    const ROLE: Role = Role::GRAPHICS_OBJECT;
    const ALT_ROLES: &'static [Role] = &[Role::None];
    const INPUT: Input = Input::Display;
    const PARTS: bool = false;
    const STOPS: bool = false;
    const OVERLAYS: bool = false;
    type Style = MarksStyle;
    type Output = Response;

    fn style(_: &StyleCx<'_>, _: MarksStyleKey) -> MarksStyle {
        MarksStyle { metrics: Metrics::new() }
    }

    fn measure(&mut self, _: &MeasureCx<'_, Self>) -> Vec2 {
        Vec2::ZERO
    }

    fn paint(&mut self, ui: &mut PaintUi<'_>, cx: &Cx<'_, Self>) {
        let Some(space) = canvas_space(&cx.env) else { return };
        let width = ((self.width * space.view.zoom) as f32).max(THINNEST);
        ui.draw().clipped(cx.rect, |draw| {
            for mark in self.marks {
                let points = on_screen(&space.view, mark);
                let [r, g, b] = mark.ink.rgb();
                draw.stroke_path(points.clone(), DataWidth::points(width + HALO), DataColor::new(Color32::WHITE));
                draw.stroke_path(points, DataWidth::points(width), DataColor::new(Color32::from_rgb(r, g, b)));
            }
        });
    }

    fn finish(self, cx: Cx<'_, Self>) -> Response {
        cx.response.clone()
    }
}

/// Show what is drawn on document `idx` over its canvas.
pub(crate) fn show(app: &PhotocraftApp, ui: &mut egui::Ui, rect: Rect, idx: usize) {
    let Some(st) = app.session.documents().get(idx) else { return };
    let marks = app.assistant.sketch.marks(st.doc.id);
    if !marks.is_empty() {
        let longer = f64::from(st.doc.size.width.max(st.doc.size.height));
        Marks::new(tl!("What you drew for the assistant"), marks, width(longer)).show_at(ui, rect);
    }
}
