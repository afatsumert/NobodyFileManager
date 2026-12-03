use crate::i18n::{text as tr, interpolate as trf};
use eframe::egui::{Context, Id};
use serde::Deserialize;
use std::{collections::VecDeque, io, sync::{Arc, Mutex, mpsc}};

#[derive(Clone, Deserialize)]
pub struct Conflict {
    name: String,
    source_size: Option<u64>,
    target_size: Option<u64>,
    #[serde(default)]
    different_kind: bool,
}

#[derive(Clone, Copy)]
pub enum Choice { Replace, Cancel, KeepBoth }

impl Choice {
    pub fn code(self) -> &'static str {
        match self { Self::Replace => "replace", Self::Cancel => "cancel", Self::KeepBoth => "keep" }
    }
}

#[derive(Clone, Default)]
struct Queue(Arc<Mutex<VecDeque<(Conflict, mpsc::Sender<Choice>)>>>);

fn queue(ctx: &Context) -> Queue {
    ctx.data_mut(|data| data.get_temp_mut_or_default::<Queue>(Id::new("ftp-copy-conflicts")).clone())
}

pub fn resolve(ctx: &Context, conflict: Conflict) -> io::Result<Choice> {
    let (send, receive) = mpsc::channel();
    queue(ctx).0.lock().unwrap().push_back((conflict, send));
    ctx.request_repaint();
    receive.recv().map_err(io::Error::other)
}

pub fn is_open(ctx: &Context) -> bool { !queue(ctx).0.lock().unwrap().is_empty() }

pub fn show(ctx: &Context) {
    let queue = queue(ctx);
    let Some(conflict) = queue.0.lock().unwrap().front().map(|(conflict, _)| conflict.clone()) else { return };
    let size = |bytes: Option<u64>| bytes.map_or_else(|| tr("unknown").into(), |n| trf("bytes", &[("0", format!("{}", super::format_size(n))), ("n", format!("{}", n))]));
    let (choice, close) = crate::glass::modal(ctx, Id::new("ftp-upload-conflict"), 420.0, |ui| {
        ui.heading(tr("an_item_with_this_name_already_exists"));
        ui.label(&conflict.name);
        ui.add_space(4.0);
        ui.label(trf("local_file", &[("0", format!("{}", size(conflict.source_size)))]));
        ui.label(trf("server_item", &[("0", format!("{}", size(conflict.target_size)))]));
        if conflict.different_kind { ui.weak(tr("items_of_different_types_cannot_overwrite_each_other")); }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(!conflict.different_kind, eframe::egui::Button::new(tr("overwrite"))).clicked() {
                Some(Choice::Replace)
            } else if ui.button(tr("keep_both")).clicked() { Some(Choice::KeepBoth) }
            else if ui.button(tr("cancel_2")).clicked() { Some(Choice::Cancel) }
            else { None }
        }).inner
    });
    if let Some(choice) = choice.or_else(|| close.then_some(Choice::Cancel)) {
        if let Some((_, send)) = queue.0.lock().unwrap().pop_front() { let _ = send.send(choice); }
        ctx.request_repaint();
    }
}

pub fn close_all(ctx: &Context) { queue(ctx).0.lock().unwrap().clear(); }
