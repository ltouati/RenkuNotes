// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

#![forbid(unsafe_code)]

mod ui;

use crate::ui::{NotesLaunchConfig, NotesView};
use gpui::{AppContext, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};
use gpui_renku::RenkuPlatform;
use renku_kit::HaikuTheme;
use renku_notes::i18n::{APP_SIGNATURE, Catalog};
use renku_notes::model::{ViewMode, extract_title_and_snippet, safe_ui_scale};
use renku_notes::storage::{
    default_vault_dir, export_note_html, export_note_markdown, read_note_content,
};
use std::path::{Component, PathBuf};
use std::process::ExitCode;

fn print_help() {
    println!("Notes — Native Markdown & BFS-Indexed Notes for RenkuOS");
    println!();
    println!("Usage: renku-notes [options] [file.md]");
    println!("  --vault <dir>           Use a custom notes vault directory (default: ~/Notes)");
    println!("  --file <path>           Open a standalone Markdown file");
    println!("  --view <edit|split|preview> Initial editor/preview view mode");
    println!("  --export-html <out.html> Headlessly export --file as HTML5");
    println!("  --export-md <out.md>     Headlessly export --file as Markdown");
    println!("  --dark / --light        Force Dark or Light theme");
    println!("  --locale <locale>       Override locale (en, de, es, fr, ja)");
    println!("  --headless-frames <N>   Render N software headless frames and exit (1..=300)");
    println!("  --e2e-actions <path>    Run bounded scripted E2E GUI actions from file");
    println!("  -h, --help              Show this help message");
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
    let mut initial_view = ViewMode::Split;
    let mut export_html_out: Option<PathBuf> = None;
    let mut export_md_out: Option<PathBuf> = None;
    let mut force_dark: Option<bool> = None;
    let mut locale_override: Option<String> = None;
    let mut headless_frames: Option<u32> = None;
    let mut e2e_actions_path: Option<PathBuf> = None;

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
            "--view" => match args.next().as_deref() {
                Some("edit") => initial_view = ViewMode::Edit,
                Some("split") => initial_view = ViewMode::Split,
                Some("preview") => initial_view = ViewMode::Preview,
                _ => {
                    eprintln!("Error: --view requires 'edit', 'split', or 'preview'");
                    return ExitCode::FAILURE;
                }
            },
            "--export-html" => match args.next() {
                Some(p) => export_html_out = Some(resolve_cli_path(&p)),
                None => {
                    eprintln!("Error: --export-html requires an output path");
                    return ExitCode::FAILURE;
                }
            },
            "--export-md" => match args.next() {
                Some(p) => export_md_out = Some(resolve_cli_path(&p)),
                None => {
                    eprintln!("Error: --export-md requires an output path");
                    return ExitCode::FAILURE;
                }
            },
            "--dark" => force_dark = Some(true),
            "--light" => force_dark = Some(false),
            "--locale" => {
                let Some(loc) = args.next() else {
                    eprintln!("Error: --locale requires a locale code");
                    return ExitCode::FAILURE;
                };
                locale_override = Some(loc);
            }
            "--headless-frames" => {
                let Some(v) = args.next() else {
                    eprintln!("Error: --headless-frames requires a frame count");
                    return ExitCode::FAILURE;
                };
                let Ok(n) = v.parse::<u32>() else {
                    eprintln!("Error: invalid --headless-frames '{v}'");
                    return ExitCode::FAILURE;
                };
                if n == 0 {
                    eprintln!("Error: --headless-frames must be >= 1");
                    return ExitCode::FAILURE;
                }
                headless_frames = Some(n.clamp(1, 300));
            }
            "--e2e-actions" => {
                let Some(p) = args.next() else {
                    eprintln!("Error: --e2e-actions requires a file path");
                    return ExitCode::FAILURE;
                };
                let resolved = resolve_cli_path(&p);
                if resolved
                    .components()
                    .any(|c| matches!(c, Component::ParentDir))
                {
                    eprintln!("Error: --e2e-actions path must not contain '..'");
                    return ExitCode::FAILURE;
                }
                e2e_actions_path = Some(resolved);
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

    if export_html_out.is_some() || export_md_out.is_some() {
        let Some(src) = initial_file.as_ref() else {
            eprintln!("[ERROR] --export-html / --export-md requires --file <path>");
            return ExitCode::FAILURE;
        };
        let content = match read_note_content(src) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("[ERROR] read note failed: {e}");
                return ExitCode::FAILURE;
            }
        };
        let fallback_name = src
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Untitled");
        let (title, _, _) = extract_title_and_snippet(&content, fallback_name);
        if let Some(out) = export_html_out {
            if let Err(e) = export_note_html(&out, &title, &content) {
                eprintln!("[ERROR] export HTML failed: {e}");
                return ExitCode::FAILURE;
            }
            println!("[OK] exported HTML -> {}", out.display());
        }
        if let Some(out) = export_md_out {
            if let Err(e) = export_note_markdown(&out, &content) {
                eprintln!("[ERROR] export Markdown failed: {e}");
                return ExitCode::FAILURE;
            }
            println!("[OK] exported Markdown -> {}", out.display());
        }
        return ExitCode::SUCCESS;
    }

    let catalog = Catalog::load_for_locale(locale_override.as_deref());
    let platform = if let Some(frames) = headless_frames {
        RenkuPlatform::new_headless_software(frames)
    } else {
        match RenkuPlatform::new(APP_SIGNATURE) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("Failed to initialize RenkuPlatform: {e}");
                return ExitCode::FAILURE;
            }
        }
    };

    Application::with_platform(platform).run(move |cx| {
        let mut theme = match force_dark {
            Some(true) => HaikuTheme::dark(),
            Some(false) => HaikuTheme::light(),
            None if headless_frames.is_some() => HaikuTheme::light(),
            None => HaikuTheme::from_system(),
        };
        if headless_frames.is_none() && force_dark.is_some() {
            let sys = HaikuTheme::from_system();
            theme.plain_font_size = sys.plain_font_size;
            theme.bold_font_size = sys.bold_font_size;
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
        let window_title = catalog.tr("Notes").to_string();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(window_title.into()),
                ..Default::default()
            }),
            focus: true,
            show: true,
            ..Default::default()
        };
        let cfg = NotesLaunchConfig {
            vault_dir,
            initial_file,
            initial_view,
            e2e_actions_path,
            headless: headless_frames.is_some(),
        };
        cx.open_window(options, move |window, cx| {
            window.set_rem_size(px(16.0 * ui_scale));
            cx.new(|cx| NotesView::new(theme, catalog, cfg, window, cx))
        })
        .detach();
    });

    ExitCode::SUCCESS
}
