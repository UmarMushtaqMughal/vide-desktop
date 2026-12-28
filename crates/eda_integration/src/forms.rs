//! The dialogs for new projects and new files.

use crate::files::{self, NewUnit};
use crate::projects;
use eda_manifest::BuildGraph;
use eda_project::{Template, UvmComponent, check_identifier, project_identifier};
use gpui::{
    Action, App, AppContext as _, Context, DismissEvent, Entity, EventEmitter, FocusHandle,
    Focusable, PathPromptOptions, Render, SharedString, Subscription, WeakEntity, Window,
};
use project::DirectoryLister;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use ui::prelude::*;
use ui::{KeyBinding, Modal, ModalFooter, ModalHeader, Section, TintColor};
use ui_input::{ErasedEditorEvent, InputField};
use workspace::{ModalView, OpenPathPromptMode, Workspace};
use zed_actions::editor::{MoveDown, MoveUp};

fn field<V: 'static>(
    placeholder: &str,
    tab: isize,
    window: &mut Window,
    cx: &mut Context<V>,
) -> (Entity<InputField>, Subscription) {
    let input = cx.new(|cx| InputField::new(window, cx, placeholder).tab_index(tab));
    let form = cx.weak_entity();
    let editor = input.read(cx).editor().clone();
    let on_event = move |event: ErasedEditorEvent, _: &mut Window, cx: &mut App| {
        if event == ErasedEditorEvent::BufferEdited {
            form.update(cx, |_, cx| cx.notify()).ok();
        }
    };
    let subscription = editor.subscribe(Box::new(on_event), window, cx);
    (input, subscription)
}

fn labelled(label: &'static str, content: impl IntoElement) -> impl IntoElement {
    v_flex().w_full().gap_1().child(Label::new(label).size(LabelSize::Small)).child(content)
}

fn footer(
    label: &str,
    is_ready: bool,
    preview: String,
    on_confirm: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> ModalFooter {
    ModalFooter::new()
        .start_slot(Label::new(preview).size(LabelSize::Small).color(Color::Muted).truncate_start())
        .end_slot(
            h_flex()
                .gap_1()
                .child(
                    Button::new("cancel", "Cancel")
                        .key_binding(small_key(&menu::Cancel, cx))
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(menu::Cancel), cx)
                        }),
                )
                .child(
                    Button::new("confirm", label.to_owned())
                        .style(ButtonStyle::Tinted(TintColor::Accent))
                        .disabled(!is_ready)
                        .key_binding(small_key(&menu::Confirm, cx))
                        .on_click(move |_, window, cx| on_confirm(window, cx)),
                ),
        )
}

fn small_key(action: &dyn Action, cx: &App) -> KeyBinding {
    KeyBinding::for_action(action, cx).size(rems_from_px(12_f32))
}

/// Asks for the name, folder and template of a new project.
pub struct NewProjectForm {
    workspace: WeakEntity<Workspace>,
    name: Entity<InputField>,
    folder: Entity<InputField>,
    template: Template,
    is_creating: bool,
    /// What went wrong when the project was to be created.
    failure: Option<SharedString>,
    _subscriptions: [Subscription; 2],
}

impl NewProjectForm {
    pub fn new(
        workspace: WeakEntity<Workspace>,
        folder: &Path,
        template: Template,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (name, on_name) = field("my_design", 1, window, cx);
        let (folder_field, on_folder) = field("C:\\Projects", 2, window, cx);
        folder_field.read(cx).editor().clone().set_text(&folder.to_string_lossy(), window, cx);
        window.focus(&name.focus_handle(cx), cx);
        Self {
            workspace,
            name,
            folder: folder_field,
            template,
            is_creating: false,
            failure: None,
            _subscriptions: [on_name, on_folder],
        }
    }

    /// The folder and name, or what is wrong with them.
    fn entered(&self, cx: &App) -> Result<(PathBuf, String), (Option<String>, Option<String>)> {
        let name = self.name.read(cx).text(cx).trim().to_owned();
        let folder = PathBuf::from(self.folder.read(cx).text(cx).trim());
        let folder_problem = (!folder.is_absolute()).then(|| "enter a complete path".to_owned());
        let name_problem = match project_identifier(&name, self.template) {
            Err(problem) => Some(problem),
            Ok(_) => {
                let target = folder.join(&name);
                let is_occupied = std::fs::read_dir(&target)
                    .map_or(target.exists(), |mut entries| entries.next().is_some());
                is_occupied.then(|| format!("{} already exists", target.display()))
            }
        };
        if name_problem.is_none() && folder_problem.is_none() {
            Ok((folder, name))
        } else {
            Err((name_problem, folder_problem))
        }
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let chosen = workspace.update(cx, |workspace, cx| {
            let options = PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some("Choose Directory".into()),
            };
            let fs = workspace.app_state().fs.clone();
            let lister = DirectoryLister::Local(workspace.project().clone(), fs);
            let mode = OpenPathPromptMode::SelectPath;
            workspace.prompt_for_open_path(options, lister, mode, window, cx)
        });
        cx.spawn_in(window, async move |this, cx| {
            let chosen = chosen.await.ok().flatten();
            let Some(path) = chosen.and_then(|chosen| chosen.paths.into_iter().next()) else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                let editor = this.folder.read(cx).editor().clone();
                editor.set_text(&path.to_string_lossy(), window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn choose(&mut self, step: isize, cx: &mut Context<Self>) {
        let count = Template::ALL.len() as isize;
        let at = Template::ALL.iter().position(|template| *template == self.template);
        let next = (at.unwrap_or(0) as isize + step).rem_euclid(count);
        self.template = Template::ALL[next as usize];
        cx.notify();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok((folder, name)) = self.entered(cx) else {
            return;
        };
        if std::mem::replace(&mut self.is_creating, true) {
            return;
        }
        cx.notify();
        let creating =
            projects::create(self.workspace.clone(), folder, name, self.template, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = creating.await;
            this.update(cx, |this, cx| {
                this.is_creating = false;
                match result {
                    Ok(()) => cx.emit(DismissEvent),
                    Err(error) => {
                        this.failure = Some(error.to_string().into());
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }
}

impl Focusable for NewProjectForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }
}

impl EventEmitter<DismissEvent> for NewProjectForm {}

impl ModalView for NewProjectForm {}

impl Render for NewProjectForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entered = self.entered(cx);
        let is_untouched = self.name.read(cx).is_empty(cx);
        let (name_problem, folder_problem) = match &entered {
            Ok(_) => (None, None),
            Err((name, folder)) => (name.clone().filter(|_| !is_untouched), folder.clone()),
        };
        self.name.update(cx, |name, cx| name.set_error(name_problem, cx));
        self.folder.update(cx, |folder, cx| folder.set_error(folder_problem, cx));

        let colors = cx.theme().colors();
        let (accent, border) = (colors.border_focused, colors.border_variant);
        let (hover, chosen) = (colors.element_hover, colors.element_selected);
        let templates = Template::ALL.into_iter().enumerate().map(|(at, template)| {
            let is_chosen = template == self.template;
            let icon = match template {
                Template::Verilog => IconName::FileCode,
                Template::Blank => IconName::File,
                Template::Directed => IconName::Screen,
                Template::Uvm => IconName::Blocks,
            };
            h_flex()
                .id(("template", at))
                .w_full()
                .gap_3()
                .px_3()
                .py_1p5()
                .rounded_md()
                .border_1()
                .border_color(if is_chosen { accent } else { border })
                .when(is_chosen, |this| this.bg(chosen))
                .when(!is_chosen, |this| this.hover(move |style| style.bg(hover)))
                .cursor_pointer()
                .child(Icon::new(icon).color(if is_chosen { Color::Accent } else { Color::Muted }))
                .child(v_flex().flex_1().min_w_0().child(Label::new(template.title())).child(
                    Label::new(template.description()).size(LabelSize::Small).color(Color::Muted),
                ))
                .when(is_chosen, |this| this.child(Icon::new(IconName::Check).color(Color::Accent)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.template = template;
                    cx.notify();
                }))
        });
        let preview = match &entered {
            Ok((folder, name)) => format!("Creates {}", folder.join(name).display()),
            Err(_) => String::new(),
        };
        let this = cx.weak_entity();
        let confirm = move |window: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| this.confirm(window, cx)).ok();
        };
        let label = if self.is_creating { "Creating…" } else { "Create" };
        let is_ready = entered.is_ok() && !self.is_creating;
        div()
            .key_context("NewEdaProject")
            .w(rems(34.))
            .elevation_3(cx)
            .on_action(cx.listener(|_, _: &menu::Cancel, _, cx| cx.emit(DismissEvent)))
            .on_action(cx.listener(|this, _: &menu::Confirm, window, cx| this.confirm(window, cx)))
            .on_action(cx.listener(|this, _: &menu::SelectNext, _, cx| this.choose(1, cx)))
            .on_action(cx.listener(|this, _: &menu::SelectPrevious, _, cx| this.choose(-1, cx)))
            .on_action(cx.listener(|this, _: &MoveDown, _, cx| this.choose(1, cx)))
            .on_action(cx.listener(|this, _: &MoveUp, _, cx| this.choose(-1, cx)))
            .child(
                Modal::new("new-eda-project", None)
                    .header(ModalHeader::new().headline(if self.template == Template::Verilog {
                        "New Verilog Project"
                    } else {
                        "New SystemVerilog Project"
                    }))
                    .section(
                        Section::new().child(
                            v_flex()
                                .gap_3()
                                .child(labelled("Project Name", self.name.clone()))
                                .child(labelled(
                                    "Target Directory",
                                    h_flex()
                                        .gap_2()
                                        .items_start()
                                        .child(self.folder.clone())
                                        .child(
                                            Button::new("browse", "Browse…")
                                                .style(ButtonStyle::Outlined)
                                                .size(ButtonSize::Large)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.browse(window, cx);
                                                })),
                                        ),
                                ))
                                .child(labelled("Template", v_flex().gap_1().children(templates)))
                                .children(self.failure.clone().map(|failure| {
                                    Label::new(failure).size(LabelSize::Small).color(Color::Error)
                                })),
                        ),
                    )
                    .footer(footer(label, is_ready, preview, confirm, cx)),
            )
    }
}

/// Asks for the name of a new module, or for the kind and name of a new UVM class.
pub struct NewUnitForm {
    workspace: WeakEntity<Workspace>,
    /// `None` for a module.
    component: Option<UvmComponent>,
    name: Entity<InputField>,
    /// Relative to `root`.
    folder: Entity<InputField>,
    root: PathBuf,
    graph: Option<Arc<BuildGraph>>,
    _subscriptions: [Subscription; 2],
}

impl NewUnitForm {
    pub fn new(
        workspace: WeakEntity<Workspace>,
        component: Option<UvmComponent>,
        (root, directory): (PathBuf, PathBuf),
        graph: Option<Arc<BuildGraph>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = if component.is_none() { "fifo" } else { "bus_driver" };
        let (name, on_name) = field(placeholder, 1, window, cx);
        let (folder, on_folder) = field("The folder of the project", 2, window, cx);
        let inside = directory.strip_prefix(&root).unwrap_or(&directory).to_string_lossy();
        folder.read(cx).editor().clone().set_text(&inside, window, cx);
        window.focus(&name.focus_handle(cx), cx);
        let _subscriptions = [on_name, on_folder];
        Self { workspace, component, name, folder, root, graph, _subscriptions }
    }

    fn directory(&self, cx: &App) -> Result<PathBuf, String> {
        let entered = self.folder.read(cx).text(cx);
        let mut directory = self.root.clone();
        for part in Path::new(entered.trim()).components() {
            match part {
                Component::Normal(name) => directory.push(name),
                Component::CurDir => {}
                _ => return Err("enter a folder inside the project".into()),
            }
        }
        if directory.is_file() { Err("this is a file".into()) } else { Ok(directory) }
    }

    fn unit(&self, directory: PathBuf, cx: &App) -> Result<NewUnit, String> {
        let name = self.name.read(cx).text(cx).trim().to_owned();
        check_identifier(&name)?;
        let unit = NewUnit { component: self.component, name, directory };
        if unit.path().exists() {
            return Err(format!("{} already exists", self.shown(&unit.path())));
        }
        if let Some(other) = self.graph.as_ref().and_then(|graph| graph.defined_in(&unit.name)) {
            return Err(format!("{} already defines it", self.shown(other.as_path())));
        }
        Ok(unit)
    }

    fn shown(&self, path: &Path) -> String {
        path.strip_prefix(&self.root).unwrap_or(path).display().to_string()
    }

    fn choose(&mut self, step: isize, cx: &mut Context<Self>) {
        if let Some(component) = &mut self.component {
            let count = UvmComponent::ALL.len() as isize;
            let at = UvmComponent::ALL.iter().position(|other| other == component);
            let next = (at.unwrap_or(0) as isize + step).rem_euclid(count);
            *component = UvmComponent::ALL[next as usize];
            cx.notify();
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(unit) = self.directory(cx).and_then(|directory| self.unit(directory, cx)) else {
            return;
        };
        self.workspace
            .update(cx, |workspace, cx| files::create_unit(workspace, unit, window, cx))
            .ok();
        cx.emit(DismissEvent);
    }
}

impl Focusable for NewUnitForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }
}

impl EventEmitter<DismissEvent> for NewUnitForm {}

impl ModalView for NewUnitForm {}

impl Render for NewUnitForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let directory = self.directory(cx);
        let folder_problem = directory.as_ref().err().cloned();
        let unit = directory.map(|directory| self.unit(directory, cx));
        let is_untouched = self.name.read(cx).is_empty(cx);
        let name_problem = match &unit {
            Ok(Err(problem)) if !is_untouched => Some(problem.clone()),
            _ => None,
        };
        self.name.update(cx, |name, cx| name.set_error(name_problem, cx));
        self.folder.update(cx, |folder, cx| folder.set_error(folder_problem, cx));
        let unit = unit.and_then(|unit| unit);
        let preview = match &unit {
            Ok(unit) => format!("Creates {}", self.shown(&unit.path())),
            Err(_) => String::new(),
        };
        let kinds = self.component.map(|chosen| {
            let kinds = UvmComponent::ALL.map(|component| {
                Button::new(component.base_class(), component.base_class())
                    .style(ButtonStyle::Outlined)
                    .label_size(LabelSize::Small)
                    .toggle_state(component == chosen)
                    .selected_style(ButtonStyle::Tinted(TintColor::Accent))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.component = Some(component);
                        window.focus(&this.name.focus_handle(cx), cx);
                        cx.notify();
                    }))
            });
            labelled("Base Class", h_flex().flex_wrap().gap_1().children(kinds))
        });
        let (headline, label) = match self.component {
            None => ("New SystemVerilog Module", "Module Name"),
            Some(_) => ("New UVM Component", "Class Name"),
        };
        let this = cx.weak_entity();
        let confirm = move |window: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| this.confirm(window, cx)).ok();
        };
        div()
            .key_context("NewEdaUnit")
            .w(rems(32.))
            .elevation_3(cx)
            .on_action(cx.listener(|_, _: &menu::Cancel, _, cx| cx.emit(DismissEvent)))
            .on_action(cx.listener(|this, _: &menu::Confirm, window, cx| this.confirm(window, cx)))
            .on_action(cx.listener(|this, _: &MoveDown, _, cx| this.choose(1, cx)))
            .on_action(cx.listener(|this, _: &MoveUp, _, cx| this.choose(-1, cx)))
            .child(
                Modal::new("new-eda-unit", None)
                    .header(ModalHeader::new().headline(headline))
                    .section(
                        Section::new().child(
                            v_flex()
                                .gap_3()
                                .children(kinds)
                                .child(labelled(label, self.name.clone()))
                                .child(labelled("Folder", self.folder.clone())),
                        ),
                    )
                    .footer(footer("Create", unit.is_ok(), preview, confirm, cx)),
            )
    }
}
