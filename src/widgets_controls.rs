//! Labels are English and translated here; values and names from outside are passed as they are.
// The later pages of the port use what no page uses yet.
#![allow(dead_code)]
use crate::i18n::tr;
use crate::icons::{self, Icon};
use crate::theme::{self, fs, pal, r};
use crate::widgets::*;
use egui::{pos2, vec2, Align, Align2, Color32, CornerRadius, FontId, Frame, Id, Key, Layout, Margin, Rect, Response, Sense, Stroke, StrokeKind, TextEdit, Ui, UiBuilder, WidgetInfo, Role};

/// The box of a field with a text edit in it; the outline turns blue while typing.
fn field(ui: &mut Ui, value: &mut String, hint: &str, width: f32, secret: bool, search: bool) -> Response {
    let p = pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(width.min(ui.available_width()), theme::CTRL_H), Sense::hover());
    let radius = f32::from(r::CTRL);
    let background = ui.painter().add(egui::Shape::Noop);
    let mut inner = rect.shrink2(vec2(10.0, 0.0));
    if search {
        let icon = Rect::from_center_size(pos2(inner.left() + 7.0, rect.center().y), vec2(14.0, 14.0));
        icons::draw(ui.painter(), Icon::Search, icon, p.ink3);
        inner.min.x += 20.0;
    }
    let edit = TextEdit::singleline(value)
        .frame(Frame::NONE)
        .margin(Margin::ZERO)
        .password(secret)
        .font(FontId::proportional(fs::SM))
        .hint_text(egui::RichText::new(tr(hint)).size(fs::SM).color(p.ink3))
        .desired_width(inner.width())
        .align(Align2::LEFT_CENTER);
    // a child of its own: `put` would move the cursor back to the end of the text
    let resp = ui.new_child(UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center))).add(edit);
    let typing = resp.has_focus();
    let (fill, line) = match (search, typing) {
        (true, false) => (p.track, p.ctrl_line),
        (true, true) => (p.surface, p.blue.gamma_multiply(0.45)),
        (false, false) => (p.surface, p.border),
        (false, true) => (p.surface, p.blue),
    };
    ui.painter().set(background, egui::epaint::RectShape::new(rect, radius, fill, Stroke::new(1.0, line), StrokeKind::Inside));
    resp
}

/// A search or filter box with a magnifier.
pub fn search_field(ui: &mut Ui, value: &mut String, hint: &str, width: f32) -> Response {
    field(ui, value, hint, width, false, true)
}

/// A text field of forms and dialogs; `secret` shows dots.
pub fn text_input(ui: &mut Ui, value: &mut String, hint: &str, width: f32, secret: bool) -> Response {
    field(ui, value, hint, width, secret, false)
}

/// A drop-down of fixed choices. Returns true when another one was picked.
pub fn select(ui: &mut Ui, salt: &str, sel: &mut usize, labels: &[&str], width: f32) -> bool {
    let p = pal(ui);
    let before = *sel;
    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        for state in [&mut w.inactive, &mut w.hovered, &mut w.open] {
            state.weak_bg_fill = p.surface;
            state.bg_stroke = Stroke::new(1.0, p.border);
        }
        w.hovered.bg_stroke.color = p.blue.gamma_multiply(0.6);
        let shown = labels.get(*sel).map(|l| tr(l)).unwrap_or_default();
        egui::ComboBox::from_id_salt(salt).width(width).selected_text(rt(shown, fs::SM, p.ink)).show_ui(ui, |ui| {
            for (i, l) in labels.iter().enumerate() {
                ui.selectable_value(sel, i, rt(*l, fs::SM, p.ink));
            }
        });
    });
    *sel != before
}

/// A pill switch. `label` names it for tooltips and screen readers; draw the text beside it yourself.
pub fn toggle(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let p = pal(ui);
    let (rect, mut resp) = ui.allocate_exact_size(vec2(36.0, 20.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let name = tr(label);
    resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), *on, &name));
    ui.painter().rect_filled(rect, 10.0, if *on { p.blue } else { p.border_strong });
    let x = rect.left() + if *on { 26.0 } else { 10.0 };
    ui.painter().circle_filled(pos2(x, rect.center().y), 7.0, Color32::WHITE);
    focus_ring(ui, rect, 10.0, &resp);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A 16 px check box with its label, which can be clicked too.
pub fn checkbox(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let p = pal(ui);
    let text = tr(label);
    let galley = ui.painter().layout_no_wrap(text.clone(), FontId::proportional(fs::BASE), p.ink);
    let (rect, mut resp) = ui.allocate_exact_size(vec2(24.0 + galley.size().x, 22.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), *on, &text));
    let b = Rect::from_center_size(pos2(rect.left() + 8.0, rect.center().y), vec2(16.0, 16.0));
    let line = if *on || resp.hovered() { p.blue } else { p.border_strong };
    ui.painter().rect(b, f32::from(r::XS), if *on { p.blue } else { p.surface }, Stroke::new(1.0, line), StrokeKind::Inside);
    if *on {
        icons::draw(ui.painter(), Icon::Check, b.shrink(2.0), Color32::WHITE);
    }
    ui.painter().galley(pos2(rect.left() + 24.0, rect.center().y - galley.size().y / 2.0), galley, p.ink);
    focus_ring(ui, b, f32::from(r::XS), &resp);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A slider over `min..=max`; the left and right arrows move it by `step` while it has the focus.
pub fn slider(ui: &mut Ui, value: &mut f32, min: f32, max: f32, step: f32, label: &str) -> Response {
    let p = pal(ui);
    let (rect, mut resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click_and_drag());
    let track = Rect::from_center_size(rect.center(), vec2((rect.width() - 18.0).max(1.0), 5.0));
    let before = *value;
    if let Some(at) = resp.interact_pointer_pos() {
        let f = ((at.x - track.left()) / track.width()).clamp(0.0, 1.0);
        *value = min + (f * (max - min) / step).round() * step;
    }
    if resp.clicked() || resp.drag_started() {
        resp.request_focus();
    }
    if resp.has_focus() {
        ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
        let steps = ui.input(|i| i.num_presses(Key::ArrowRight) as f32 - i.num_presses(Key::ArrowLeft) as f32);
        *value += steps * step;
    }
    *value = value.clamp(min, max);
    if *value != before {
        resp.mark_changed();
    }
    let name = tr(label);
    resp.widget_info(|| WidgetInfo::slider(ui.is_enabled(), f64::from(*value), &name));
    let f = if max > min { (*value - min) / (max - min) } else { 0.0 };
    let knob = pos2(track.left() + f * track.width(), track.center().y);
    ui.painter().rect_filled(track, 2.5, p.border);
    ui.painter().rect_filled(Rect::from_min_max(track.min, pos2(knob.x, track.bottom())), 2.5, p.blue);
    ui.painter().circle(knob, 8.0, Color32::WHITE, Stroke::new(2.0, p.blue));
    if resp.has_focus() {
        ui.painter().circle_stroke(knob, 11.0, Stroke::new(3.0, p.blue.gamma_multiply(0.25)));
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A centred dialog over a dimmed page, with a title and a close button. The second value is true
/// when it should be closed: the button, Esc, or a click beside it.
pub fn modal<R>(ctx: &egui::Context, id: Id, width: f32, title: &str, add: impl FnOnce(&mut Ui) -> R) -> (R, bool) {
    let p = theme::pal_for(ctx.global_style().visuals.dark_mode);
    let shadow = egui::Shadow { offset: [0, 16], blur: 48, spread: 0, color: Color32::from_black_alpha(p.modal_shadow) };
    let frame = Frame::new().fill(p.surface).corner_radius(CornerRadius::same(r::LG)).shadow(shadow).inner_margin(Margin::same(20));
    let screen = ctx.content_rect().size();
    let shown = egui::Modal::new(id).backdrop_color(p.backdrop).frame(frame).show(ctx, |ui| {
        ui.set_width(width.min(screen.x - 72.0));
        let mut close = false;
        ui.horizontal(|ui| {
            ui.label(rt(title, fs::LG, p.ink).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| close = icon_action(ui, Icon::Close, Variant::Ghost, "Close").clicked());
        });
        ui.add_space(8.0);
        let out = egui::ScrollArea::vertical().max_height(screen.y * 0.9 - 80.0).min_scrolled_height(screen.y * 0.9 - 80.0).show(ui, add).inner;
        (out, close)
    });
    let close = shown.should_close();
    let (out, button) = shown.inner;
    (out, button || close)
}

/// Asks "yes or no". Call it every frame: `open` is whether the question is being asked.
/// `Some(true)` yes, `Some(false)` no. The focus starts on "Cancel", and when the dialog is
/// gone it returns to what had it before.
pub fn confirm(ctx: &egui::Context, id: Id, open: bool, title: &str, text: &str, yes: &str, danger: bool) -> Option<bool> {
    if !open {
        // not sooner, egui still blocks the page in the frame after the dialog
        if let Some(Some(old)) = ctx.data_mut(|d| d.remove_temp::<Option<Id>>(id)) {
            ctx.memory_mut(|m| m.request_focus(old));
        }
        return None;
    }
    let p = theme::pal_for(ctx.global_style().visuals.dark_mode);
    // what had the focus before, kept while the dialog is open
    let before: Option<Option<Id>> = ctx.data(|d| d.get_temp(id));
    let focused = ctx.memory(|m| m.focused());
    let (answer, close) = modal(ctx, id, 380.0, title, |ui| {
        ui.label(rt(text, fs::BASE, p.ink2));
        ui.add_space(12.0);
        ui.allocate_ui_with_layout(vec2(ui.available_width(), theme::CTRL_H), Layout::left_to_right(Align::Center), |ui| {
            // right-aligned, "Cancel" first for the Tab key
            let width = |s: &str| text_width(ui, &tr(s), fs::SM) + 24.0;
            let space = ui.available_width() - width("Cancel") - width(yes) - ui.spacing().item_spacing.x * 2.0;
            ui.add_space(space.max(0.0));
            let cancel = button(ui, "Cancel", false);
            let ok = button_as(ui, yes, if danger { Variant::DangerSolid } else { Variant::Primary });
            if before.is_none() {
                ctx.data_mut(|d| d.insert_temp(id, focused));
                cancel.request_focus();
            }
            if ok.clicked() {
                Some(true)
            } else {
                cancel.clicked().then_some(false)
            }
        })
        .inner
    });
    answer.or(close.then_some(false))
}

/// The header row of a table: 11 px, with a line under it. One width per column.
pub fn table_header(ui: &mut Ui, columns: &[(&str, f32)]) {
    let p = pal(ui);
    let total: f32 = columns.iter().map(|c| c.1).sum::<f32>() + 24.0;
    let (rect, _) = ui.allocate_exact_size(vec2(total, 28.0), Sense::hover());
    let mut x = rect.left() + 12.0;
    for (name, w) in columns {
        let cell = fit(ui, &tr(name), fs::XS, w - 8.0);
        ui.painter().text(pos2(x, rect.center().y), Align2::LEFT_CENTER, cell, FontId::proportional(fs::XS), p.ink3);
        x += w;
    }
    ui.painter().line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, p.hairline));
}

/// A table row with the columns of its header. A rounded tint follows the pointer and the
/// whole row can be clicked; `cell` draws column number `i`.
pub fn table_row(ui: &mut Ui, id: impl std::hash::Hash + std::fmt::Debug, widths: &[f32], mut cell: impl FnMut(&mut Ui, usize)) -> Response {
    let p = pal(ui);
    let total: f32 = widths.iter().sum::<f32>() + 24.0;
    let (rect, _) = ui.allocate_exact_size(vec2(total, 34.0), Sense::hover());
    let resp = ui.interact(rect, ui.scope_id().with(("row", id)), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, f32::from(r::SM), p.hover);
    }
    let mut x = rect.left() + 12.0;
    for (i, w) in widths.iter().enumerate() {
        let at = Rect::from_min_size(pos2(x, rect.top()), vec2(w - 8.0, rect.height()));
        let mut child = ui.new_child(UiBuilder::new().id_salt(("cell", i, resp.id)).max_rect(at).layout(Layout::left_to_right(Align::Center)));
        child.set_clip_rect(at.intersect(ui.clip_rect()));
        cell(&mut child, i);
        x += w;
    }
    ui.painter().line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, p.hairline.gamma_multiply(0.75)));
    focus_ring(ui, rect, f32::from(r::SM), &resp);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// `kv` for a value from outside that can be copied: an address, a key. "—" offers no copy.
pub fn kv_copy(ui: &mut Ui, label: &str, value: &str) {
    let p = pal(ui);
    ui.horizontal(|ui| {
        ui.set_min_height(theme::CTRL_H);
        ui.label(rt(label, fs::BASE, p.ink2));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if value != "—" && icon_action(ui, Icon::Copy, Variant::Ghost, "Copy").clicked() {
                ui.ctx().copy_text(value.into());
            }
            ui.add(egui::Label::new(raw(value, fs::BASE, p.ink)).truncate());
        });
    });
}

/// How a thing is doing; the dot after its name.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Ok,
    Warn,
    Bad,
    Off,
}

pub fn status_dot(ui: &mut Ui, tone: Tone) {
    let p = pal(ui);
    dot(ui, match tone {
        Tone::Ok => p.ok,
        Tone::Warn => p.warn,
        Tone::Bad => p.bad,
        Tone::Off => p.offline,
    });
}

/// What a list shows when there is nothing: an icon, a line, and perhaps a button.
/// Returns true when the button was pressed.
pub fn empty_state(ui: &mut Ui, icon: Icon, text: &str, action: Option<&str>) -> bool {
    let p = pal(ui);
    let mut pressed = false;
    ui.vertical_centered(|ui| {
        ui.add_space(24.0);
        let (r, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
        icons::draw(ui.painter(), icon, r, p.ink3);
        ui.add_space(6.0);
        ui.label(rt(text, fs::BASE, p.ink2));
        if let Some(a) = action {
            ui.add_space(8.0);
            pressed = button(ui, a, false).clicked();
        }
        ui.add_space(24.0);
    });
    pressed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_control_draws_in_both_themes() {
        for dark in [false, true] {
            let ctx = egui::Context::default();
            theme::apply(&ctx, dark);
            let (mut text, mut on, mut sel, mut v) = (String::new(), true, 0, 5.0);
            for _ in 0..2 {
                let _ = crate::draw_frame(&ctx, Default::default(), |ui| {
                    for enabled in [true, false] {
                        ui.add_enabled_ui(enabled, |ui| {
                            for k in [Variant::Primary, Variant::Secondary, Variant::Ghost, Variant::Danger, Variant::DangerSolid] {
                                button_as(ui, "Cancel", k);
                                icon_action(ui, Icon::Close, k, "Close");
                            }
                            seg(ui, &mut sel, &["System", "Light"], false);
                            seg_outline(ui, &mut sel, &["System", "Light"]);
                            search_field(ui, &mut text, "Search", 200.0);
                            text_input(ui, &mut text, "Password", 200.0, true);
                            select(ui, "s", &mut sel, &["System", "Light"], 120.0);
                            toggle(ui, &mut on, "Live refresh");
                            checkbox(ui, &mut on, "Live refresh");
                            slider(ui, &mut v, 0.0, 10.0, 1.0, "Live refresh");
                        });
                    }
                    table_header(ui, &[("Copy", 100.0)]);
                    table_row(ui, 1, &[100.0], |ui, _| status_dot(ui, Tone::Off));
                    kv_copy(ui, "Copy", "192.0.2.1");
                    empty_state(ui, Icon::Search, "Search", Some("Cancel"));
                });
                let _ = confirm(&ctx, Id::unique("q"), true, "Confirm", "Cancel", "Confirm", true);
            }
            assert_eq!((v, on), (5.0, true), "drawing changes nothing");
        }
    }
}
