//! Overlays: things drawn on top of the main panes (leap labels, help, theme
//! picker). Each overlay extends `impl App` with its own renderer.

mod attachment_viewer;
mod capture;
mod emoji;
mod help;
mod inline_tags;
mod leap;
mod notes;
mod search;
mod tag_jump;
mod theme_picker;
mod which_key;
