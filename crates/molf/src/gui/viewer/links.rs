//! Keyboard access to Markdown links, using the same explicit navigation as clicks.
use super::{DocumentView, Presentation, markdown};
use crate::t;
use gpui::{App, AppContext as _, Context, Entity, Focusable as _, Render, SharedString, Task, WeakEntity, Window, div, prelude::*, px};
use gpui_component::{ActiveTheme as _, WindowExt as _, command::{Command, CommandItem, CommandState}, v_flex};
use std::sync::Arc;

pub(super) fn open(owner: WeakEntity<DocumentView>, source: Arc<Presentation>, revision: u64, window: &mut Window, cx: &mut App) {
    let search = cx.new(|cx| CommandState::new(window, cx));
    let view = cx.new(|cx| {
        let task = cx.spawn(async move |this: WeakEntity<LinkPicker>, cx| {
            let links = cx.background_executor().spawn(async move { markdown::links(&source.text) }).await;
            let _ = this.update(cx, |this, cx| { this.links = links; this.loading = false; cx.notify(); });
        });
        LinkPicker { owner, revision, search: search.clone(), links: Vec::new(), visible: Vec::new(), loading: true, _task: task }
    });
    window.open_dialog(cx, move |dialog, _, _| {
        let view = view.clone();
        dialog.w(px(600.)).p_0().close_button(false).content(move |content, _, _| content.child(view.clone()))
    });
    window.defer(cx, move |window, cx| search.focus_handle(cx).focus(window, cx));
}
struct LinkPicker {
    owner: WeakEntity<DocumentView>,
    revision: u64,
    search: Entity<CommandState>,
    links: Vec<markdown::DocumentLink>,
    visible: Vec<String>,
    loading: bool,
    _task: Task<()>,
}
impl Render for LinkPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).query(cx);
        self.visible.clear();
        let items = self.links.iter().filter_map(|link| {
            crate::gui::palette::fuzzy_score(&query, &format!("{} {}", link.label, link.url))?;
            self.visible.push(link.url.clone());
            let label = SharedString::from(link.label.clone());
            let url = SharedString::from(link.url.clone());
            Some(CommandItem::new().label(label.clone()).child(move |_, cx| {
                v_flex().child(label.clone()).child(div().text_xs().text_color(cx.theme().muted_foreground).child(url.clone()))
            }))
        }).collect::<Vec<_>>();
        let loading = self.loading;
        let confirm = cx.listener(|this, index: &gpui_component::IndexPath, window, cx| {
            let Some(url) = this.visible.get(index.row).cloned() else { return; };
            window.close_dialog(cx);
            let _ = this.owner.update(cx, |owner, cx| {
                if owner.rendered_revision != this.revision
                    || !owner.state.as_ref().is_some_and(|state| state.revision == this.revision && state.status == molf_proto::DocumentStatus::Ready)
                {
                    owner.workspace.update(cx, |_, cx| cx.emit(crate::gui::workspace::Notice(t!("viewer-links-changed"))));
                    return;
                }
                owner.follow_link(&url, cx);
            });
        });
        Command::new(&self.search).bordered(false).filterable(false).placeholder(t!("viewer-links-search"))
            .max_h(px(360.)).items(items)
            .empty(move |_, _, _| div().p_4().child(if loading { t!("viewer-loading") } else { t!("viewer-links-empty") }))
            .on_query(cx.listener(|_, _, _, cx| cx.notify()))
            .on_confirm(move |index, window, cx| confirm(&index, window, cx))
    }
}
