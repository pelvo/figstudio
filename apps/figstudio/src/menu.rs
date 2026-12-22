//! Shared menu state and actions; renderers never implement the commands themselves.
use crate::{App, Tool};

/// Whether this is the desktop build (some exports need crates the web build leaves out).
const NATIVE: bool = cfg!(not(target_arch = "wasm32"));

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Action {
    Open,
    OpenLink,
    SaveCopy,
    Undo,
    Redo,
    CopyText,
    CopyForFigma,
    PasteFromFigma,
    DuplicateSelection,
    DeleteSelection,
    SelectAllText,
    SelectChild,
    SelectParent,
    ExportSettings,
    ExportPage(f64),
    ExportSelection(f64),
    ExportPageSvg,
    ExportPageJpg(f64),
    ExportSelectionSvg,
    ExportSelectionJpg(f64),
    ExportPagePdf,
    ExportSelectionPdf,
    CloseTab,
    Quit,
    ZoomFit,
    ActualSize,
    ToggleLayers,
    ToggleProperties,
    CommandBar,
    SpaceIcon,
    RenameSpace,
    SpaceColour,
    ResetSpace,
    FindOnPage,
    FindNext,
    FindPrevious,
    NextSpace,
    PreviousSpace,
    /// The space at this place in the footer (0-based).
    GoToSpace(usize),
    Settings,
    Appearance(Appearance),
    ReduceMotion,
    AgentAccess,
    About,
    /// Help → Welcome tour: the welcome sheet and the tips again (`onboarding.rs`).
    Welcome,
    SelectTool(Tool),
    ClearSelection,
    ZoomBy(f32),
    /// Start or stop prototype Preview (`preview.rs`).
    Preview,
    /// Start or stop Present: Preview filling the window, without the editor around it.
    Present,
    /// Preview: the next (`true`) or previous frame of the page.
    PreviewStep(bool),
    /// How Preview and Present size the screen.
    PreviewScaling(crate::preview::Scaling),
    /// Preview: back to the flow's first screen.
    PreviewRestart,
    #[cfg(target_arch = "wasm32")]
    CjkFont(crate::cjk::Variant),
    /// An edit command on the selection (Edit menu, right-click menu, shortcuts).
    Edit(crate::editor::commands::EditCmd),
}

/// View > Appearance: follow the system, or force light or dark.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

impl From<egui::ThemePreference> for Appearance {
    fn from(preference: egui::ThemePreference) -> Self {
        match preference {
            egui::ThemePreference::System => Self::System,
            egui::ThemePreference::Light => Self::Light,
            egui::ThemePreference::Dark => Self::Dark,
        }
    }
}

impl Appearance {
    fn label(self) -> &'static str {
        match self {
            Self::System => "Match system",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    fn preference(self) -> egui::ThemePreference {
        match self {
            Self::System => egui::ThemePreference::System,
            Self::Light => egui::ThemePreference::Light,
            Self::Dark => egui::ThemePreference::Dark,
        }
    }
}

#[derive(Debug)]
pub(crate) struct Item {
    pub label: &'static str,
    pub action: Option<Action>,
    pub enabled: bool,
    pub checked: Option<bool>,
    pub children: Vec<Item>,
}

impl Item {
    fn action(label: &'static str, action: Action, enabled: bool) -> Self {
        Self {
            label,
            action: Some(action),
            enabled,
            checked: None,
            children: vec![],
        }
    }
    fn group(label: &'static str, children: Vec<Self>) -> Self {
        Self {
            label,
            action: None,
            enabled: true,
            checked: None,
            children,
        }
    }
    fn separator() -> Self {
        Self::group("", vec![])
    }
    fn checked(label: &'static str, action: Action, checked: bool) -> Self {
        Self {
            checked: Some(checked),
            ..Self::action(label, action, true)
        }
    }
}

pub(crate) fn tree(app: &App) -> Vec<Item> {
    tree_for(app, cfg!(target_arch = "wasm32"))
}

/// Menu items for desktop (`browser == false`) or browser (`browser == true`).
pub(crate) fn tree_for(app: &App, browser: bool) -> Vec<Item> {
    let has_tab = app.tabs.get(app.active).is_some();
    let selection = app
        .tabs
        .get(app.active)
        .is_some_and(|t| t.selection.is_some());
    let export = |label, selection_only| Item {
        enabled: if selection_only { selection } else { has_tab },
        ..Item::group(
            label,
            [1.0, 2.0, 3.0]
                .into_iter()
                .map(|scale| {
                    let action = if selection_only {
                        Action::ExportSelection(scale)
                    } else {
                        Action::ExportPage(scale)
                    };
                    Item::action(
                        match scale {
                            1.0 => "@1x…",
                            2.0 => "@2x…",
                            _ => "@3x…",
                        },
                        action,
                        true,
                    )
                })
                .collect(),
        )
    };
    let mut view = vec![
        Item::action("Find on page…", Action::FindOnPage, has_tab),
        Item::separator(),
        Item::action("Zoom to fit", Action::ZoomFit, has_tab),
        Item::action("Actual size", Action::ActualSize, has_tab),
        Item::action("Zoom in", Action::ZoomBy(1.25), has_tab),
        Item::action("Zoom out", Action::ZoomBy(0.8), has_tab),
        Item::separator(),
        Item::checked(
            "Preview prototype",
            Action::Preview,
            app.tabs
                .get(app.active)
                .and_then(|t| t.preview.as_ref())
                .is_some_and(|p| !p.present),
        ),
        Item::checked(
            "Present prototype",
            Action::Present,
            app.tabs
                .get(app.active)
                .and_then(|t| t.preview.as_ref())
                .is_some_and(|p| p.present),
        ),
        Item::group(
            "Prototype scaling",
            crate::preview::Scaling::ALL
                .into_iter()
                .map(|s| {
                    Item::checked(
                        s.label(),
                        Action::PreviewScaling(s),
                        app.preview_scaling == s,
                    )
                })
                .collect(),
        ),
        Item::separator(),
        Item::checked("Sidebar", Action::ToggleLayers, app.show_left),
        Item::checked("Properties panel", Action::ToggleProperties, app.show_right),
        Item::action("Command bar…", Action::CommandBar, true),
        Item::separator(),
        Item::group(
            "Appearance",
            [Appearance::System, Appearance::Light, Appearance::Dark]
                .into_iter()
                .map(|a| Item::checked(a.label(), Action::Appearance(a), app.appearance == a))
                .collect(),
        ),
        Item::checked("Reduce motion", Action::ReduceMotion, app.reduce_motion),
    ];
    #[cfg(target_arch = "wasm32")]
    view.push(Item::group(
        "CJK font",
        crate::cjk::Variant::ALL
            .into_iter()
            .map(|v| Item::checked(v.label(), Action::CjkFont(v), app.web.font_choice == v))
            .collect(),
    ));
    if cfg!(any(feature = "mcp", target_arch = "wasm32")) {
        view.push(Item::action("Agent access…", Action::AgentAccess, true));
    }
    let can_undo = app
        .tabs
        .get(app.active)
        .is_some_and(|t| t.history.can_undo());
    let can_redo = app
        .tabs
        .get(app.active)
        .is_some_and(|t| t.history.can_redo());
    let edit = vec![
        Item::action("Undo", Action::Undo, can_undo),
        Item::action("Redo", Action::Redo, can_redo),
        Item::separator(),
        Item::action(
            "Copy text",
            Action::CopyText,
            app.tabs
                .get(app.active)
                .is_some_and(|t| t.selected_text().is_some()),
        ),
        // Off in the browser build, which cannot write Figma's clipboard format.
        Item::action(
            "Copy for Figma",
            Action::CopyForFigma,
            selection && !browser,
        ),
        // Kept on while the menu bar owns ⌘V: a focused field takes its paste through it.
        Item::action(
            "Paste from Figma",
            Action::PasteFromFigma,
            has_tab || app.native_owns(Action::PasteFromFigma),
        ),
        Item::action("Duplicate layer", Action::DuplicateSelection, selection),
        Item::action("Delete layer", Action::DeleteSelection, selection),
        Item::separator(),
    ]
    .into_iter()
    .chain(edit_items(app.tabs.get(app.active)))
    .collect::<Vec<_>>();
    vec![
        Item::group(
            "File",
            vec![
                Item::action("Open…", Action::Open, true),
                Item::action("Open Figma link…", Action::OpenLink, true),
                export("Export page as PNG", false),
                export("Export selection as PNG", true),
                Item::action("Export page as SVG…", Action::ExportPageSvg, has_tab),
                Item::action("Export page as JPG…", Action::ExportPageJpg(1.0), has_tab),
                Item::action(
                    "Export page as JPG at 2x…",
                    Action::ExportPageJpg(2.0),
                    has_tab,
                ),
                Item::action(
                    "Export selection as SVG…",
                    Action::ExportSelectionSvg,
                    selection,
                ),
                // PDF is desktop-only (see svg2pdf in Cargo.toml): shown disabled in the browser.
                Item::action(
                    "Export page as PDF…",
                    Action::ExportPagePdf,
                    has_tab && NATIVE,
                ),
                Item::action(
                    "Export selection as PDF…",
                    Action::ExportSelectionPdf,
                    selection && NATIVE,
                ),
                Item::action(
                    "Export selection as JPG…",
                    Action::ExportSelectionJpg(1.0),
                    selection,
                ),
                Item::action(
                    "Export selection as JPG at 2x…",
                    Action::ExportSelectionJpg(2.0),
                    selection,
                ),
                Item::action("Save copy…", Action::SaveCopy, has_tab),
                Item::separator(),
                Item::action("Close file", Action::CloseTab, has_tab),
                Item::action("Settings…", Action::Settings, true),
                Item::action("Quit", Action::Quit, !browser),
            ],
        ),
        Item::group("Edit", edit),
        Item::group("View", view),
        Item::group(
            "Space",
            vec![
                Item::action("Change space icon…", Action::SpaceIcon, has_tab),
                Item::action("Rename space…", Action::RenameSpace, has_tab),
                Item::action("Edit theme colour…", Action::SpaceColour, has_tab),
                Item::separator(),
                Item::action("Reset space look", Action::ResetSpace, has_tab),
                Item::separator(),
                Item::action("Next space", Action::NextSpace, app.tabs.len() > 1),
                Item::action("Previous space", Action::PreviousSpace, app.tabs.len() > 1),
            ],
        ),
        Item::group(
            "Help",
            vec![
                Item::action("Welcome tour", Action::Welcome, true),
                Item::action("About figstudio", Action::About, true),
            ],
        ),
    ]
}

/// The right-click menu's edit part: duplicate and delete, then [`edit_items`].
pub(crate) fn context_edit_items(tab: &crate::tab::Tab) -> Vec<Item> {
    let any = !tab.selected().is_empty();
    let mut items = vec![
        Item::action("Duplicate layer", Action::DuplicateSelection, any),
        Item::action("Delete layer", Action::DeleteSelection, any),
        Item::separator(),
    ];
    items.extend(edit_items(Some(tab)));
    items
}

/// The arrange, component and vector commands, shared by the Edit menu and the right-click
/// menus. Each is enabled when it applies to the selection.
pub(crate) fn edit_items(tab: Option<&crate::tab::Tab>) -> Vec<Item> {
    use crate::editor::commands::EditCmd as C;
    use figstudio_fig::edit::vector_net::BooleanOp as B;
    use figstudio_fig::edit::{AlignEdge as E, Axis as A, ZOrder as Z};
    let item = |cmd: C| {
        Item::action(
            cmd.label(),
            Action::Edit(cmd),
            tab.is_some_and(|t| cmd.enabled(t)),
        )
    };
    vec![
        item(C::Group),
        item(C::Ungroup),
        item(C::FrameSelection),
        Item::group(
            "Arrange",
            vec![
                item(C::Reorder(Z::Front)),
                item(C::Reorder(Z::Forward)),
                item(C::Reorder(Z::Backward)),
                item(C::Reorder(Z::Back)),
                Item::separator(),
                item(C::Flip(A::Horizontal)),
                item(C::Flip(A::Vertical)),
                item(C::Rotate90(true)),
                item(C::Rotate90(false)),
            ],
        ),
        Item::group(
            "Align",
            vec![
                item(C::Align(E::Left)),
                item(C::Align(E::HCenter)),
                item(C::Align(E::Right)),
                Item::separator(),
                item(C::Align(E::Top)),
                item(C::Align(E::VCenter)),
                item(C::Align(E::Bottom)),
                Item::separator(),
                item(C::Distribute(A::Horizontal)),
                item(C::Distribute(A::Vertical)),
            ],
        ),
        Item::separator(),
        item(C::ToggleVisible),
        item(C::ToggleLocked),
        Item::separator(),
        item(C::CreateComponent),
        item(C::DetachInstance),
        Item::group(
            "Boolean",
            vec![
                item(C::Boolean(B::Union)),
                item(C::Boolean(B::Subtract)),
                item(C::Boolean(B::Intersect)),
                item(C::Boolean(B::Exclude)),
                Item::separator(),
                item(C::Flatten),
                item(C::OutlineStroke),
                item(C::UseAsMask),
            ],
        ),
    ]
}

impl App {
    pub(crate) fn apply(&mut self, action: Action, ctx: &egui::Context) {
        // The native menu still works while the unsaved-edits question is up: nothing acts
        // behind it (a close would swap the question, an edit would change what it is about).
        if self.unsaved.is_some() {
            return;
        }
        // A menu used while the welcome sheet is up (the native menu still works): the
        // person has moved on, so the sheet makes way.
        if !matches!(action, Action::Welcome | Action::Quit) {
            self.onboarding.finish_welcome();
        }
        match action {
            Action::Open => self.open_dialog(ctx),
            Action::OpenLink => {
                self.link.window = true;
                self.link.focus = true;
            }
            Action::SaveCopy => {
                self.save_copy(ctx);
            }
            Action::Undo => {
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    match crate::editor::undo_tab(tab) {
                        Ok(Some(label)) => self.toast(ctx, format!("Undid: {label}"), false),
                        Ok(None) => {}
                        Err(e) => self.toast(ctx, e, true),
                    }
                }
            }
            Action::Redo => {
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    match crate::editor::redo_tab(tab) {
                        Ok(Some(label)) => self.toast(ctx, format!("Redid: {label}"), false),
                        Ok(None) => {}
                        Err(e) => self.toast(ctx, e, true),
                    }
                }
            }
            Action::CopyForFigma => {
                if let Some(tab) = self.tabs.get(self.active) {
                    match crate::editor::copy_selection_for_figma(ctx, tab) {
                        Ok(msg) => self.toast(ctx, msg, false),
                        Err(e) => self.toast(ctx, e, true),
                    }
                }
            }
            Action::PasteFromFigma => {
                let fallback = self.pending_paste_text.take();
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    match crate::editor::paste_from_clipboard_or_text(tab, fallback.as_deref()) {
                        Ok(msg) => self.toast(ctx, msg, false),
                        Err(e) => self.toast(ctx, e, true),
                    }
                }
            }
            Action::DuplicateSelection => {
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    match crate::editor::duplicate_selection(tab) {
                        Ok(msg) => self.toast(ctx, msg, false),
                        Err(e) => self.toast(ctx, e, true),
                    }
                }
            }
            Action::Edit(cmd) => {
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    match crate::editor::commands::run(tab, cmd) {
                        Ok(msg) => self.toast(ctx, msg, false),
                        Err(e) => self.toast(ctx, e, true),
                    }
                }
            }
            Action::DeleteSelection => {
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    match crate::editor::delete_selection(tab) {
                        Ok(msg) => self.toast(ctx, msg, false),
                        Err(e) => self.toast(ctx, e, true),
                    }
                }
            }
            Action::CopyText => {
                if let Some(tab) = self.tabs.get_mut(self.active)
                    && let Some(text) = tab.selected_text()
                {
                    tab.pending_copy = Some(crate::copy::Item::text("Copy text", "text", text));
                }
            }
            Action::SelectChild | Action::SelectParent => {
                // Enter on a layer with a top image fill edits the image; otherwise it selects a child.
                if let Some(tab) = self.tabs.get_mut(self.active)
                    && !(action == Action::SelectChild && tab.start_image_edit())
                {
                    tab.select_relative(action == Action::SelectChild);
                }
            }
            // Text being selected gets all its text; otherwise every layer on the page, as in
            // Figma.
            Action::SelectAllText => {
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    if tab.text_select.is_some() {
                        tab.select_all_text();
                    } else {
                        let layers: Vec<_> = tab
                            .doc
                            .children(tab.page)
                            .iter()
                            .copied()
                            .filter(|&id| {
                                tab.doc.node(id).is_some_and(|n| {
                                    n.data.flag("visible") != Some(false)
                                        && n.data.flag("locked") != Some(true)
                                })
                            })
                            .collect();
                        tab.select_all_of(&layers);
                    }
                }
            }
            Action::ExportSettings => self.export_settings(ctx),
            Action::ExportPage(scale) => {
                self.export(ctx, false, crate::worker::ExportFormat::Png(scale))
            }
            Action::ExportSelection(scale) => {
                self.export(ctx, true, crate::worker::ExportFormat::Png(scale))
            }
            Action::ExportPageSvg => self.export(ctx, false, crate::worker::ExportFormat::Svg(1.0)),
            Action::ExportPageJpg(scale) => {
                self.export(ctx, false, crate::worker::ExportFormat::Jpeg(scale))
            }
            Action::ExportSelectionSvg => {
                self.export(ctx, true, crate::worker::ExportFormat::Svg(1.0))
            }
            Action::ExportSelectionJpg(scale) => {
                self.export(ctx, true, crate::worker::ExportFormat::Jpeg(scale))
            }
            Action::ExportPagePdf => self.export(ctx, false, crate::worker::ExportFormat::Pdf(1.0)),
            Action::ExportSelectionPdf => {
                self.export(ctx, true, crate::worker::ExportFormat::Pdf(1.0))
            }
            Action::CloseTab => self.close(self.active),
            Action::Quit => self.quit(ctx),
            Action::ToggleLayers => self.show_left = !self.show_left,
            Action::ToggleProperties => self.show_right = !self.show_right,
            Action::CommandBar => self.command.toggle(ctx),
            Action::SpaceIcon | Action::RenameSpace | Action::SpaceColour => {
                let kind = match action {
                    Action::SpaceIcon => crate::space_editor::Popover::Icon,
                    Action::RenameSpace => crate::space_editor::Popover::Rename,
                    _ => crate::space_editor::Popover::Colour,
                };
                self.commit_space_editor();
                self.space_editing = self
                    .tabs
                    .get(self.active)
                    .map(|tab| crate::space_editor::SpaceEditor::new(tab, kind, ctx));
            }
            Action::ResetSpace => {
                self.commit_space_editor();
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    tab.style = Default::default();
                    let title = tab.title();
                    self.spaces
                        .remember(crate::spaces::FileId::of(tab, &title), &tab.style);
                }
            }
            Action::FindOnPage => self.find.show(),
            Action::FindNext | Action::FindPrevious => {
                if self.find.is_open() {
                    self.find.step(action == Action::FindNext);
                }
            }
            Action::NextSpace | Action::PreviousSpace => {
                let n = self.tabs.len();
                if n > 0 {
                    let step = if action == Action::NextSpace {
                        1
                    } else {
                        n - 1
                    };
                    // From the Recents page (after the last space): the first or the last.
                    self.active = if self.active >= n {
                        if action == Action::NextSpace {
                            0
                        } else {
                            n - 1
                        }
                    } else {
                        (self.active + step) % n
                    };
                }
            }
            Action::GoToSpace(i) => {
                if i < self.tabs.len() {
                    self.active = i;
                }
            }
            Action::Appearance(appearance) => {
                self.appearance = appearance;
                ctx.set_theme(appearance.preference());
            }
            Action::ReduceMotion => {
                self.reduce_motion = !crate::anim::reduced(ctx);
                crate::anim::set_reduced(ctx, self.reduce_motion);
            }
            Action::SelectTool(tool) => self.tool = tool,
            Action::ZoomFit => {
                if let Some(t) = self.tab() {
                    match t.preview.as_ref() {
                        Some(p) => t.fit_node = Some(p.player.screen()),
                        None => t.fit_pending = true,
                    }
                }
            }
            Action::Preview | Action::Present => {
                let present = action == Action::Present;
                let started = self.tab().map(|t| match &t.preview {
                    // The other mode switches over; the same one stops.
                    Some(p) if p.present != present => {
                        t.stop_preview();
                        t.start_preview(present)
                    }
                    Some(_) => {
                        t.stop_preview();
                        true
                    }
                    None => t.start_preview(present),
                });
                if started == Some(false) {
                    self.toast(ctx, "Nothing to preview: this page has no frames.", false);
                }
            }
            Action::PreviewStep(forward) => {
                if let Some(t) = self.tab() {
                    t.preview_step(forward);
                }
            }
            Action::PreviewScaling(scaling) => {
                self.preview_scaling = scaling;
                if let Some(t) = self.tab()
                    && let Some(p) = &t.preview
                {
                    t.fit_node = Some(p.player.screen());
                }
            }
            Action::PreviewRestart => {
                if let Some(t) = self.tab() {
                    t.preview_go(None);
                }
            }
            Action::ActualSize => {
                if let Some(t) = self.tab() {
                    t.zoom_centre(1.0);
                }
            }
            Action::ZoomBy(factor) => {
                if let Some(t) = self.tab() {
                    t.zoom_centre(t.view.zoom * factor);
                }
            }
            Action::ClearSelection => {
                if let Some(t) = self.tab()
                    && t.text_select.take().is_none()
                {
                    t.select(None);
                }
            }
            Action::AgentAccess => self.settings.show(Some(crate::settings::Tab::Agents), ctx),
            Action::About => self.settings.show(Some(crate::settings::Tab::About), ctx),
            Action::Welcome => {
                self.settings.hide();
                self.command.hide();
                self.onboarding.show_again(ctx);
            }
            Action::Settings => self.settings.show(None, ctx),
            #[cfg(target_arch = "wasm32")]
            Action::CjkFont(v) => self.web.select_cjk_font(v, ctx),
        }
    }
}

#[cfg(test)]
#[path = "menu_tests.rs"]
mod tests;
