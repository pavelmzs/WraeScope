//! WraeScope: цена предмета под курсором по Alt+E.
#![cfg_attr(not(test), windows_subsystem = "windows")]
#![cfg_attr(not(windows), allow(dead_code))]

mod crowd;
mod eval;
mod exped;
mod exped_atlas;
mod exped_book;
mod exped_db;
mod exped_log;
mod exped_vision;
mod field;
mod helper;
mod icons;
mod league;
mod lot;
mod maps;
mod meta;
mod pack;
mod parse;
mod png;
mod price;
mod scan;
mod settings;
mod stay;
mod tablets;
mod tags;
#[cfg(test)]
mod tests;
mod trade;
mod unid;
mod uniq;
mod update;
mod waters;
#[cfg(windows)]
mod win;

fn main() {
    #[cfg(windows)]
    win::run();
}
