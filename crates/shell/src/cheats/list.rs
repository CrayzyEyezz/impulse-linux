//! The rows: pinned first, then the trainer's categories, each foldable; a filter over them.

use client::{
    Load,
    library::{Game, Support},
    trainer::{PINNED, Sheet},
};
use gpui_kit::{
    AnyElement, Context, Div, FontWeight, IntoElement, SharedString,
    component::{h_flex, scroll::ScrollableElement, v_flex},
    div,
    prelude::*,
    px, rgb, uniform_list,
};

use i18n::Arg;

/// One row of the virtual list: a section header or a cheat.
enum Entry {
    Section { at: usize, id: String, title: SharedString, count: usize, folded: bool, divided: bool },
    Cheat { number: usize, index: usize },
}

use super::{CheatList, Printed};
// A header and a cheat share one height: the list measures one row and repeats it.
const ROW: f32 = 42.;

use crate::{
    hotkeys::caps,
    run::run_note,
    ui::{
        assets::Icon,
        key,
        text::{failed, t, tf},
        theme::*,
        widgets::{button, filter, fitted, icon, icon_button, mono, notice, tip, tracked},
    },
};

impl CheatList {
    pub(super) fn cheats(&self, game: Option<&Game>, cx: &Context<Self>) -> Div {
        let column = v_flex().size_full().min_w_0().gap(px(12.));
        let Some(game) = game else { return column };
        if game.support == Support::NoTrainer {
            return column.child(self.no_trainer(game, cx));
        }
        let running = self.is_running(cx);
        let trainers = self.trainers.read(cx);
        let sheet = match trainers.get(&game.id) {
            Some(Load::Ready(sheet)) => sheet,
            Some(Load::Failed(failure)) => {
                return column.child(notice(
                    t(cx, key::CHEATS_FAILED_TAG),
                    t(cx, key::CHEATS_FAILED),
                    failed(cx, key::CHEATS_FAILED_BODY, failure),
                ));
            }
            // The disk answers within a frame or two: a card would only flash.
            None if trainers.is_loading(&game.id) => return column,
            _ => {
                return column.child(notice(t(cx, key::CHEATS_LOADING_TAG), t(cx, key::CHEATS_LOADING), t(cx, key::CHEATS_KEPT)));
            }
        };
        let Some(printed) = self.printed.as_ref().filter(|printed| printed.game == game.id) else { return column };
        column
            .when(game.support == Support::UpdatePending, |column| column.child(update_callout(cx)))
            .when(!running, |column| {
                column.child(match game.installed() {
                    true => run_note(self.runs.read(cx), &game.id, cx),
                    false => mono(t(cx, key::CHEATS_NOT_INSTALLED), TYPE_LABEL).text_color(rgb(DIM)),
                })
            })
            .when_some(printed.notes.as_ref(), |column, notes| column.child(self.notes(notes, sheet, cx)))
            .child(self.cheat_list(game, sheet, printed, running, cx))
    }

    /// Offers the trainers of the title's other releases and the picker for any other, to an installed game.
    fn no_trainer(&self, game: &Game, cx: &Context<Self>) -> Div {
        let body = match game.others.first() {
            Some(other) => tf(cx, key::CHEATS_OTHER_STORE, &[("store", Arg::Str(&other.store))]),
            None => t(cx, key::CHEATS_NO_TRAINER_BODY),
        };
        let uses = game.others.iter().enumerate().map(|(at, other)| {
            let (id, from) = (game.id.clone(), other.record.id.clone());
            button(&tf(cx, key::CHEATS_USE_TRAINER, &[("store", Arg::Str(&other.store))])).id(("use-trainer", at)).on_click(
                cx.listener(move |list, _, _, cx| list.library.update(cx, |library, cx| library.set_trainer(&id, Some(from.clone()), cx))),
            )
        });
        let id = game.id.clone();
        let other = button(&t(cx, key::CHEATS_OTHER_TRAINER))
            .id("other-trainer")
            .on_click(cx.listener(move |list, _, window, cx| list.picker.update(cx, |picker, cx| picker.trainer(&id, window, cx))));
        notice(t(cx, key::CHEATS_NO_TRAINER_TAG), tf(cx, key::CHEATS_NO_TRAINER, &[("game", Arg::Str(&game.name))]), body)
            .when(game.installed(), |card| card.child(h_flex().flex_wrap().justify_center().gap(px(8.)).children(uses).child(other)))
    }

    fn cheat_list(&self, game: &Game, sheet: &Sheet, printed: &Printed, running: bool, cx: &Context<Self>) -> impl IntoElement {
        let query = self.filter.read(cx).value().to_lowercase();
        let (shown, rows) = self.entries(sheet, printed, &query, cx);
        let rows = div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                uniform_list("cheat-rows", rows.len(), cx.processor(|list, range: std::ops::Range<usize>, _, cx| list.visible(range, cx)))
                    .track_scroll(&self.rows_scroll)
                    .size_full(),
            )
            .vertical_scrollbar(&self.rows_scroll)
            .when(shown == 0, |rows| {
                rows.child(mono(t(cx, key::CHEATS_NO_MATCH), TYPE_LABEL).px(px(14.)).py(px(16.)).text_color(rgb(FAINT)))
            });
        v_flex()
            .flex_1()
            .min_h_0()
            .border_1()
            .border_color(line(0.09))
            .bg(alpha(BG, 0.78))
            .child(self.collections_bar(&game.id, sheet, running, cx))
            .child(
                filter(&self.filter, cx)
                    .h(px(38.))
                    .pl(px(14.))
                    .pr(px(8.))
                    .gap(px(10.))
                    .border_b_1()
                    .border_color(line(0.09))
                    .child(mono(shown_text(shown, cx), TYPE_CAPTION).flex_none().text_color(rgb(GHOST)))
                    .child(self.saved_bar(&game.id, sheet, running, cx)),
            )
            .child(rows)
    }

    /// The rows on screen. Headers count, so a folded section stays one row.
    fn visible(&self, range: std::ops::Range<usize>, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some(game) = self.game(cx) else { return Vec::new() };
        let trainers = self.trainers.read(cx);
        let Some(Load::Ready(sheet)) = trainers.get(&game.id) else { return Vec::new() };
        let Some(printed) = self.printed.as_ref().filter(|printed| printed.game == game.id) else { return Vec::new() };
        let running = self.is_running(cx);
        let query = self.filter.read(cx).value().to_lowercase();
        let (_, entries) = self.entries(sheet, printed, &query, cx);
        entries
            .get(range)
            .unwrap_or(&[])
            .iter()
            .map(|entry| match entry {
                Entry::Section { at, id, title, count, folded, divided } => {
                    self.section(*at, (id.as_str(), title.clone()), *count, *folded, *divided, cx).into_any_element()
                }
                Entry::Cheat { number, index } => self.cheat_row(*number, *index, sheet, printed, running, cx).into_any_element(),
            })
            .collect()
    }

    /// How many cheats the filter keeps, and the header or cheat at each row.
    fn entries(&self, sheet: &Sheet, printed: &Printed, query: &str, cx: &Context<Self>) -> (usize, Vec<Entry>) {
        let mut number = 0;
        let mut shown = 0;
        let mut entries = Vec::new();
        for (at, (id, cheats)) in sheet.sections().into_iter().enumerate() {
            let title = match id == PINNED {
                true => t(cx, key::CHEATS_PINNED),
                false => printed.rows[cheats[0]].category.clone(),
            };
            // Numbers are assigned before filtering and folding, so they stay stable.
            let cheats: Vec<_> = cheats
                .into_iter()
                .map(|index| {
                    number += 1;
                    (number, index)
                })
                .filter(|(_, index)| printed.rows[*index].search.contains(query))
                .collect();
            if cheats.is_empty() {
                continue;
            }
            shown += cheats.len();
            let folded = sheet.folded.contains(id);
            let divided = !entries.is_empty();
            entries.push(Entry::Section { at, id: id.to_owned(), title, count: cheats.len(), folded, divided });
            if !folded {
                entries.extend(cheats.into_iter().map(|(number, index)| Entry::Cheat { number, index }));
            }
        }
        (shown, entries)
    }

    pub(super) fn toggle_fold(&mut self, section: &str, cx: &mut Context<Self>) {
        let Some(game) = self.selected(cx) else { return };
        self.trainers.update(cx, |trainers, cx| trainers.toggle_fold(&game, section, cx));
    }

    fn toggle_pin(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(game) = self.selected(cx) else { return };
        self.trainers.update(cx, |trainers, cx| trainers.toggle_pin(&game, index, cx));
    }

    /// `section`: its id and title.
    fn section(
        &self,
        at: usize,
        (id, title): (&str, SharedString),
        count: usize,
        folded: bool,
        divided: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let chevron = if folded { Icon::ChevronRight } else { Icon::ChevronDown };
        let id = id.to_owned();
        h_flex()
            .h(px(ROW))
            .flex_none()
            .px(px(14.))
            .gap(px(10.))
            .border_b_1()
            .when(divided, |header| header.border_t_1())
            .border_color(line(0.08))
            .when(id == PINNED, |header| header.child(icon(Icon::Pin, 13., rgb(accent(cx)))))
            .child(tracked(&title, TYPE_BODY, 0.16).font_weight(FontWeight::BOLD))
            .child(mono(format!("{count:02}"), TYPE_LABEL).text_color(rgb(FAINT)))
            .child(div().flex_1())
            .child(icon_button(("fold", at), chevron, 26., 13.).on_click(cx.listener(move |list, _, _, cx| list.toggle_fold(&id, cx))))
    }

    fn cheat_row(
        &self,
        number: usize,
        index: usize,
        sheet: &Sheet,
        printed: &Printed,
        running: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let lit = accent(cx);
        let accent = rgb(lit);
        let row = &printed.rows[index];
        let live = running && sheet.is_live(index);
        let pinned = sheet.pinned.contains(&index);
        let name_color = match (live, running) {
            (true, _) => TEXT_BRIGHT,
            (false, true) => TEXT_2,
            (false, false) => DIM,
        };
        // GPUI repaints a hover style on its own only for an element with an id.
        h_flex()
            .id(("cheat", index))
            .h(px(ROW))
            .flex_none()
            .px(px(14.))
            .gap(px(12.))
            .border_b_1()
            .border_color(line(0.045))
            .map(|row| match live {
                true => row.bg(alpha(lit, 0.05)),
                false => row.hover(|style| style.bg(rgb(ROW_HOVER))),
            })
            .child(
                h_flex()
                    .w(px(48.))
                    .flex_none()
                    .gap(px(8.))
                    .child(div().size(px(7.)).border_1().map(|dot| match live {
                        true => dot.bg(accent).border_color(accent),
                        false => dot.border_color(line(0.25)),
                    }))
                    .child(mono(format!("{number:02}"), TYPE_LABEL).text_color(if live { accent } else { rgb(FAINT) })),
            )
            .child(
                // Shrinks with the caps, in proportion to their widths.
                h_flex()
                    .flex_auto()
                    .min_w_0()
                    .gap(px(8.))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(TYPE_LEAD))
                            .text_color(rgb(name_color))
                            .child(fitted("name", row.name.clone())),
                    )
                    .when_some(row.tip.clone(), |name, text| {
                        name.child(
                            div()
                                .id(("info", index))
                                .child(icon(Icon::Info, 13., rgb(FAINT)))
                                .tooltip(move |window, cx| tip(text.clone(), window, cx)),
                        )
                    })
                    .child(
                        div()
                            .id(("pin", index))
                            .group("pin")
                            .size(px(22.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_click(cx.listener(move |list, _, _, cx| list.toggle_pin(index, cx)))
                            .child(
                                icon(Icon::Pin, 12., if pinned { accent } else { rgb(GHOST) })
                                    .id(("pin-icon", index))
                                    .when(!pinned, |pin| pin.group_hover("pin", |style| style.text_color(rgb(TEXT)))),
                            ),
                    ),
            )
            .child(caps(&self.hotkeys, &printed.game, sheet, index, &row.keys, &row.shared, cx))
            .child(
                h_flex()
                    .min_w(px(printed.control_width))
                    .flex_none()
                    .justify_end()
                    .gap(px(8.))
                    .opacity(if running { 1. } else { 0.4 })
                    .child(self.control(index, sheet, printed, running, live, cx)),
            )
    }
}

fn shown_text(shown: usize, cx: &Context<CheatList>) -> SharedString {
    let padded = format!("{shown:02}");
    tf(cx, key::CHEATS_SHOWN, &[("shown", Arg::Str(&padded)), ("count", Arg::Num(shown as f64))])
}

fn update_callout(cx: &Context<CheatList>) -> impl IntoElement {
    h_flex()
        .items_start()
        .gap(px(12.))
        .px(px(14.))
        .py(px(12.))
        .border_1()
        .border_color(alpha(WARN, 0.45))
        .bg(alpha(WARN, 0.06))
        .child(icon(Icon::Warn, 18., rgb(WARN)))
        .child(
            v_flex()
                .gap(px(3.))
                .child(tracked(&t(cx, key::CHEATS_UPDATED), TYPE_FIELD, 0.14).font_weight(FontWeight::BOLD).text_color(rgb(WARN)))
                .child(div().text_size(px(TYPE_LEAD)).text_color(rgb(TEXT_2)).child(t(cx, key::CHEATS_UPDATED_BODY))),
        )
}
