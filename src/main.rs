// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#![forbid(unsafe_code)]

mod ui;

use crate::ui::NotesView;
use gpui::{AppContext, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};
use gpui_renku::RenkuPlatform;
use renku_kit::HaikuTheme;
use renku_notes::i18n::{APP_SIGNATURE, Catalog};
use renku_notes::model::safe_ui_scale;
use renku_notes::storage::default_vault_dir;
use std::path::PathBuf;
use std::process::ExitCode;

fn print_help() {
    println!("Notes — Native Markdown & BFS-Indexed Notes for RenkuOS");
    println!();
    println!("Usage: renku-notes [options] [file.md]");
    println!("  --vault <dir>       Use a custom notes vault directory (default: ~/Notes)");
    println!("  --file <path>       Open a standalone Markdown file");
    println!("  --dark / --light    Force Dark or Light theme");
    println!("  --locale <locale>   Override locale (en, de, es, fr, ja)");
    println!("  -h, --help          Show this help message");
}

fn resolve_cli_path(raw: &str) -> PathBuf {
    let p = PathBuf::from(raw);
    if p.is_absolute() {
        p
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(p)
    } else {
        p
    }
}

fn main() -> ExitCode {
    let mut vault_dir = default_vault_dir();
    let mut initial_file: Option<PathBuf> = None;
    let mut force_dark: Option<bool> = None;
    let mut locale_override: Option<String> = None;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_help();
                return ExitCode::SUCCESS;
            }
            "--vault" => {
                let Some(p) = args.next() else {
                    eprintln!("Error: --vault requires a directory path");
                    return ExitCode::FAILURE;
                };
                vault_dir = resolve_cli_path(&p);
            }
            "--file" => {
                let Some(p) = args.next() else {
                    eprintln!("Error: --file requires a file path");
                    return ExitCode::FAILURE;
                };
                initial_file = Some(resolve_cli_path(&p));
            }
            "--dark" => force_dark = Some(true),
            "--light" => force_dark = Some(false),
            "--locale" => {
                let Some(loc) = args.next() else {
                    eprintln!("Error: --locale requires a locale code");
                    return ExitCode::FAILURE;
                };
                locale_override = Some(loc);
            }
            other if !other.starts_with('-') => {
                initial_file = Some(resolve_cli_path(other));
            }
            unknown => {
                eprintln!("Error: unknown option '{unknown}' (use --help for usage)");
                return ExitCode::FAILURE;
            }
        }
    }

    let catalog = Catalog::load_for_locale(locale_override.as_deref());
    let platform = match RenkuPlatform::new(APP_SIGNATURE) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("Failed to initialize RenkuPlatform: {e}");
            return ExitCode::FAILURE;
        }
    };

    Application::with_platform(platform).run(move |cx| {
        let mut theme = HaikuTheme::from_system();
        let sys_plain = theme.plain_font_size;
        let sys_bold = theme.bold_font_size;
        if let Some(dark) = force_dark {
            theme = if dark {
                HaikuTheme::dark()
            } else {
                HaikuTheme::light()
            };
            theme.plain_font_size = sys_plain;
            theme.bold_font_size = sys_bold;
        }
        let ui_scale = safe_ui_scale(theme.plain_font_size);
        let (max_w, max_h) = cx
            .primary_display()
            .map(|d| {
                let b = d.bounds();
                (
                    (f32::from(b.size.width) - 48.0).max(760.0),
                    (f32::from(b.size.height) - 96.0).max(520.0),
                )
            })
            .unwrap_or((1000.0, 680.0));
        let win_w = (1140.0 * ui_scale).round().min(max_w);
        let win_h = (720.0 * ui_scale).round().min(max_h);
        let bounds = Bounds::centered(None, size(px(win_w), px(win_h)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Notes".into()),
                ..Default::default()
            }),
            focus: true,
            show: true,
            ..Default::default()
        };
        cx.open_window(options, move |window, cx| {
            window.set_rem_size(px(16.0 * ui_scale));
            cx.new(|cx| NotesView::new(theme, catalog, vault_dir, initial_file, window, cx))
        })
        .detach();
    });

    ExitCode::SUCCESS
}
