//! Turns a view into a panel of Zed's docks.

use crate::situation::{Situation, Stage};
use db::kvp::KeyValueStore;
use eda_panels::{EdaWorkspaceState, SchematicPanel, SeedMatrixPanel, UvmLogPanel, WaveformPanel};
use gpui::{
    Action, App, AppContext as _, BorrowAppContext as _, Context, Entity, EventEmitter,
    FocusHandle, Focusable, IntoElement, Render, Subscription, WeakEntity, Window, actions,
};
use project::Project;
use settings::SettingsStore;
use ui::Tooltip;
use ui::prelude::*;
use util::ResultExt as _;
use workspace::dock::{DockPosition, Panel, PanelEvent};
use workspace::{ToggleZoom, Workspace};

actions!(
    eda,
    [
        /// Moves the focus to the design hierarchy and the tests, or back to the editor.
        ToggleDesign,
        /// Moves the focus to the list of problems, or back to the editor.
        ToggleProblems,
        /// Moves the focus to the waveform, or back to the editor.
        ToggleWaveform,
        /// Moves the focus to the messages of the simulation, or back to the editor.
        ToggleLog,
        /// Moves the focus to the seeds of the regression, or back to the editor.
        ToggleSeeds,
        /// Moves the focus to the schematic, or back to the editor.
        ToggleSchematic,
    ]
);

/// Key context of every EDA panel.
pub const PANEL: &str = "EdaPanel";

/// What a panel can work with.
pub struct PanelContext {
    pub state: Entity<EdaWorkspaceState>,
    pub workspace: WeakEntity<Workspace>,
    pub project: Entity<Project>,
    pub situation: Entity<Situation>,
}

pub trait EdaPanel: Render + Focusable {
    /// On the tab, and for Zed to remember which panel was open.
    const NAME: &'static str;
    /// Under which the position is remembered.
    const KEY: &'static str;
    const TITLE: &'static str;
    const ICON: IconName;
    const POSITION: DockPosition;
    /// Order in the dock. Zed's own panels use 0 to 7.
    const PRIORITY: u32;
    /// Width or height to begin with.
    const SIZE: f32 = 300.;
    /// Without an `ide.toml` there is nothing to show.
    const NEEDS_PROJECT: bool = true;

    fn create(context: &PanelContext, cx: &mut Context<Self>) -> Self;
    fn toggle_action() -> Box<dyn Action>;
}

impl EdaPanel for WaveformPanel {
    const NAME: &'static str = "Waveform";
    const KEY: &'static str = "EdaWaveform";
    const TITLE: &'static str = "Waveform";
    const ICON: IconName = IconName::SignalHigh;
    const POSITION: DockPosition = DockPosition::Bottom;
    const PRIORITY: u32 = 40;

    fn create(context: &PanelContext, cx: &mut Context<Self>) -> Self {
        Self::new(context.state.clone(), cx)
    }

    fn toggle_action() -> Box<dyn Action> {
        Box::new(ToggleWaveform)
    }
}

impl EdaPanel for UvmLogPanel {
    const NAME: &'static str = "Log";
    const KEY: &'static str = "EdaUvmLog";
    const TITLE: &'static str = "Log of the build and the simulation";
    const ICON: IconName = IconName::FileTextOutlined;
    const POSITION: DockPosition = DockPosition::Bottom;
    const PRIORITY: u32 = 41;

    fn create(context: &PanelContext, cx: &mut Context<Self>) -> Self {
        Self::new(context.state.clone(), cx)
    }

    fn toggle_action() -> Box<dyn Action> {
        Box::new(ToggleLog)
    }
}

impl EdaPanel for SeedMatrixPanel {
    const NAME: &'static str = "Seeds";
    const KEY: &'static str = "EdaSeedMatrix";
    const TITLE: &'static str = "Seeds of the regression";
    const ICON: IconName = IconName::Table;
    const POSITION: DockPosition = DockPosition::Bottom;
    const PRIORITY: u32 = 42;

    fn create(context: &PanelContext, cx: &mut Context<Self>) -> Self {
        Self::new(context.state.clone(), cx)
    }

    fn toggle_action() -> Box<dyn Action> {
        Box::new(ToggleSeeds)
    }
}

impl EdaPanel for SchematicPanel {
    const NAME: &'static str = "Schematic";
    const KEY: &'static str = "EdaSchematic";
    const TITLE: &'static str = "Schematic";
    const ICON: IconName = IconName::GitGraph;
    const POSITION: DockPosition = DockPosition::Bottom;
    const PRIORITY: u32 = 43;

    fn create(context: &PanelContext, cx: &mut Context<Self>) -> Self {
        Self::new(context.state.clone(), cx)
    }

    fn toggle_action() -> Box<dyn Action> {
        Box::new(ToggleSchematic)
    }
}

pub struct DockPanel<V> {
    view: Entity<V>,
    workspace: WeakEntity<Workspace>,
    situation: Entity<Situation>,
    position: DockPosition,
    is_zoomed: bool,
    _subscription: Subscription,
}

pub fn add_panel<V: EdaPanel>(
    workspace: &mut Workspace,
    context: &PanelContext,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let remembered = KeyValueStore::global(cx).read_kvp(&position_key::<V>()).log_err().flatten();
    let position = match remembered.as_deref() {
        Some("left") => DockPosition::Left,
        Some("bottom") => DockPosition::Bottom,
        Some("right") => DockPosition::Right,
        _ => V::POSITION,
    };
    let panel = cx.new(|cx| DockPanel {
        view: cx.new(|cx| V::create(context, cx)),
        workspace: context.workspace.clone(),
        situation: context.situation.clone(),
        position,
        is_zoomed: false,
        _subscription: cx.observe(&context.situation, |_, _, cx| cx.notify()),
    });
    workspace.add_panel(panel, window, cx);
}

fn position_key<V: EdaPanel>() -> String {
    format!("{}-position", V::KEY)
}

/// Whether showing one of these panels hides the other.
pub fn share_a_dock<A: EdaPanel, B: EdaPanel>(workspace: &Workspace, cx: &App) -> bool {
    let a = workspace.panel::<DockPanel<A>>(cx).map(|panel| panel.read(cx).position);
    let b = workspace.panel::<DockPanel<B>>(cx).map(|panel| panel.read(cx).position);
    a == b
}

impl<V: EdaPanel> DockPanel<V> {
    pub fn view(&self) -> &Entity<V> {
        &self.view
    }

    fn toggle_zoom(&mut self, _: &ToggleZoom, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_zoomed {
            cx.emit(PanelEvent::ZoomOut);
        } else {
            window.focus(&self.view.focus_handle(cx), cx);
            cx.emit(PanelEvent::ZoomIn);
        }
    }

    /// Covering everything, the panel has no tab to show its name and no button to go back.
    fn render_title(&self, cx: &mut Context<Self>) -> impl IntoElement + use<V> {
        h_flex()
            .flex_none()
            .w_full()
            .h(rems_from_px(30_f32))
            .px_2()
            .gap_1p5()
            .border_b_1()
            .border_color(cx.theme().colors().border_variant)
            .bg(cx.theme().colors().tab_bar_background)
            .child(Icon::new(V::ICON).size(IconSize::Small))
            .child(Label::new(V::NAME).size(LabelSize::Small))
            .child(div().flex_1())
            .child(
                IconButton::new("restore", IconName::Minimize)
                    .icon_size(IconSize::Small)
                    .tooltip(Tooltip::for_action_title("Restore", &ToggleZoom))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_zoom(&ToggleZoom, window, cx);
                    })),
            )
    }

    fn render_without_project(&self, stage: &Stage, cx: &App) -> impl IntoElement + use<V> {
        v_flex()
            .track_focus(&self.view.focus_handle(cx))
            .size_full()
            .p_3()
            .gap_2()
            .bg(cx.theme().colors().panel_background)
            .child(Label::new(V::TITLE))
            .child(Label::new(stage.explanation()).size(LabelSize::Small).color(Color::Muted))
            .child(h_flex().flex_wrap().gap_1p5().children(stage.buttons(&self.workspace)))
    }
}

impl<V: EdaPanel> EventEmitter<PanelEvent> for DockPanel<V> {}

impl<V: EdaPanel> Focusable for DockPanel<V> {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.view.focus_handle(cx)
    }
}

impl<V: EdaPanel> Render for DockPanel<V> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let stage = self.situation.read(cx).stage().clone();
        let has_content = !V::NEEDS_PROJECT || matches!(stage, Stage::Project(_));
        v_flex()
            .key_context(PANEL)
            .on_action(cx.listener(Self::toggle_zoom))
            .size_full()
            .when(self.is_zoomed, |this| this.child(self.render_title(cx)))
            .child(div().flex_1().min_h_0().w_full().map(|this| {
                if has_content {
                    this.child(self.view.clone())
                } else {
                    this.child(self.render_without_project(&stage, cx))
                }
            }))
    }
}

impl<V: EdaPanel> Panel for DockPanel<V> {
    fn persistent_name() -> &'static str {
        V::NAME
    }

    fn panel_key() -> &'static str {
        V::KEY
    }

    fn position(&self, _: &Window, _: &App) -> DockPosition {
        self.position
    }

    fn position_is_valid(&self, _: DockPosition) -> bool {
        true
    }

    fn set_position(&mut self, position: DockPosition, _: &mut Window, cx: &mut Context<Self>) {
        self.position = position;
        let name = match position {
            DockPosition::Left => "left",
            DockPosition::Bottom => "bottom",
            DockPosition::Right => "right",
        };
        let store = KeyValueStore::global(cx);
        cx.background_spawn(async move {
            store.write_kvp(position_key::<V>(), name.into()).await.log_err();
        })
        .detach();
        // The docks ask panels for their position when the settings change.
        cx.update_global::<SettingsStore, _>(|_, _| {});
    }

    fn default_size(&self, _: &Window, _: &App) -> Pixels {
        // Beside the editor, what was made for the width of the window needs some room.
        let size = if self.position == V::POSITION { V::SIZE } else { V::SIZE.max(420.) };
        px(size)
    }

    fn icon(&self, _: &Window, _: &App) -> Option<IconName> {
        Some(V::ICON)
    }

    fn icon_tooltip(&self, _: &Window, _: &App) -> Option<&'static str> {
        Some(V::TITLE)
    }

    fn toggle_action(&self) -> Box<dyn Action> {
        V::toggle_action()
    }

    fn is_zoomed(&self, _: &Window, _: &App) -> bool {
        self.is_zoomed
    }

    fn set_zoomed(&mut self, is_zoomed: bool, _: &mut Window, cx: &mut Context<Self>) {
        self.is_zoomed = is_zoomed;
        cx.notify();
    }

    fn activation_priority(&self) -> u32 {
        V::PRIORITY
    }
}
