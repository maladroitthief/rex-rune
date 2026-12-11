//! Window and terminal `background_opacity` + `background_opacity_cells`:
//! Settings controls, CLI override isolation, and pixel-level non-double-blending checks.
use super::header_fading_tests::settle;
use super::pane_verb_tests::{framed_terminal, rect};
use super::*;
use crate::app::{panel::SettingsSection, theme::palette};
use clap::Parser;
use rex_rune::{settings::ChromeTheme, terminal_theme::TerminalTheme};
use rexrs::api::session::Layer;
use rune::render::cpu_boot::{self, Scene as CpuScene, Target as CpuTarget};
use serde_json::{Value, json};

/// Rasterise the current headless `Runtime` frame through Rune's CPU painter and return
/// straight-RGBA `(r, g, b, a)` (from premultiplied BGRA8) at `(x, y)` in logical points.
fn render_cpu(rt: &Runtime<Workspace>) -> (Vec<u8>, u32, u32) {
    let (wf, hf) = rt.viewport();
    let (w, h) = (wf.round() as u32, hf.round() as u32);
    let mut bgra = vec![0u8; (w * h * 4) as usize];
    let scene = CpuScene::new(
        &rt.instances,
        &rt.text.atlas,
        &rt.images,
        (w, h),
        rt.clear_color(),
    );
    assert_eq!(
        scene.needs_gpu(),
        None,
        "opacity scene must paint natively on cpu_boot"
    );
    cpu_boot::paint(&scene, &mut CpuTarget::new(&mut bgra, w, h), 1).expect("cpu_boot paints");
    (bgra, w, h)
}

/// Premultiplied `[r, g, b, a]` bytes at pixel `(x, y)` from a BGRA8 buffer.
fn premul_rgba(bgra: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [bgra[i + 2], bgra[i + 1], bgra[i], bgra[i + 3]]
}

fn assert_alpha_near(actual: [u8; 4], expected_alpha: u8, tol: u8, label: &str) {
    assert!(
        actual[3].abs_diff(expected_alpha) <= tol,
        "{label}: expected alpha ~{expected_alpha} (±{tol}), got premul RGBA {actual:?}"
    );
}

fn assert_premul_rgb_near(actual: [u8; 4], srgb_hex: u32, alpha: f32, tol: u8, label: &str) {
    let expected = [
        ((((srgb_hex >> 16) & 0xff) as f32) * alpha).round() as u8,
        ((((srgb_hex >> 8) & 0xff) as f32) * alpha).round() as u8,
        (((srgb_hex & 0xff) as f32) * alpha).round() as u8,
        (255.0 * alpha).round() as u8,
    ];
    for ch in 0..4 {
        assert!(
            actual[ch].abs_diff(expected[ch]) <= tol,
            "{label}: channel {ch} got {actual:?}, expected {expected:?} (tol {tol})"
        );
    }
}

fn press_key_target(rt: &mut Runtime<Workspace>, key: &str) {
    rt.click(key);
    settle(rt);
}

fn disk_json(ws: &Workspace) -> Value {
    serde_json::from_slice(&std::fs::read(&ws.settings_path).unwrap()).unwrap()
}

#[test]
fn settings_controls_step_reset_search_save_and_fit_at_minimum_size() {
    for size in [(1024., 700.), (640., 480.)] {
        let mut ws = workspace();
        ws.viewport = [size.0, size.1];
        let mut rt = Runtime::new(ws, view, size, rune::Env::new(true, 1.0));
        rt.update(|s, tx| {
            s.perform(Intent::Settings, tx);
            s.open_section(SettingsSection::Interface);
        });
        settle(&mut rt);

        // Controls are mounted and inside the viewport.
        for key in [
            "background-opacity-smaller",
            "background-opacity-larger",
            "background-opacity-reset",
            "background-opacity-cells",
        ] {
            let [x, y, w, h] = rect(&rt, key);
            assert!(w > 0. && h > 0., "{key} visible at {size:?}");
            assert!(
                x >= 0. && x + w <= size.0 + 1.,
                "{key} fits horizontally at {size:?}"
            );
            assert!(
                y >= 0. && y + h <= size.1 + 1.,
                "{key} fits vertically at {size:?}"
            );
        }
    }

    let ws = workspace();
    let mut rt = runtime(ws);
    rt.update(|s, tx| {
        s.perform(Intent::Settings, tx);
        s.open_section(SettingsSection::Interface);
    });
    settle(&mut rt);

    assert_eq!(rt.state.background_opacity(), 1.0);
    assert!(!rt.state.settings.interface.background_opacity_cells);

    // Step down twice: 100% -> 99% -> 98%.
    press_key_target(&mut rt, "background-opacity-smaller");
    assert!((rt.state.background_opacity() - 0.99).abs() < 1e-5);
    press_key_target(&mut rt, "background-opacity-smaller");
    assert!((rt.state.background_opacity() - 0.98).abs() < 1e-5);
    let saved = disk_json(&rt.state);
    assert!(
        (saved["interface"]["background_opacity"].as_f64().unwrap() - 0.98).abs() < 1e-4,
        "saved 0.98 to workspace.json: {saved}"
    );

    // Step up once: 98% -> 99%.
    press_key_target(&mut rt, "background-opacity-larger");
    assert!((rt.state.background_opacity() - 0.99).abs() < 1e-5);

    // Reset returns to 100% and omits the default field on disk.
    press_key_target(&mut rt, "background-opacity-reset");
    assert_eq!(rt.state.background_opacity(), 1.0);
    assert!(
        disk_json(&rt.state)["interface"]
            .get("background_opacity")
            .is_none(),
        "opaque default omitted from workspace.json"
    );

    // Clamps at 0% and 100%.
    rt.update(|s, tx| s.change_background_opacity(-200, tx));
    assert_eq!(rt.state.background_opacity(), 0.0);
    rt.update(|s, tx| s.change_background_opacity(200, tx));
    assert_eq!(rt.state.background_opacity(), 1.0);

    // Toggle Apply opacity to cell backgrounds on and off.
    press_key_target(&mut rt, "background-opacity-cells");
    assert!(rt.state.settings.interface.background_opacity_cells);
    assert_eq!(
        disk_json(&rt.state)["interface"]["background_opacity_cells"],
        Value::Bool(true)
    );
    press_key_target(&mut rt, "background-opacity-cells");
    assert!(!rt.state.settings.interface.background_opacity_cells);
    assert!(
        disk_json(&rt.state)["interface"]
            .get("background_opacity_cells")
            .is_none()
    );

    // Settings search indexes both rows under Interface.
    rt.update(|s, _| {
        s.settings_nav.search = rune::TextEdit::new("opacity");
        s.settings_search_changed();
    });
    let labels: Vec<&str> = rt
        .state
        .settings_nav
        .hits()
        .iter()
        .map(|r| r.label.as_str())
        .collect();
    assert!(
        labels.contains(&"Background opacity"),
        "search for 'opacity' finds Background opacity: {labels:?}"
    );
    assert!(
        labels.contains(&"Apply opacity to cell backgrounds"),
        "search for 'opacity' finds Apply opacity to cell backgrounds: {labels:?}"
    );
}

#[test]
fn cli_override_preserves_saved_opacity_until_edited_in_settings() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.json");
    let mut settings = Settings::default();
    settings.interface.background_opacity = 0.75;
    settings.save(&path).unwrap();

    let options = Options::parse_from([
        "rex-rune",
        "--endpoint",
        "unix:///nonexistent/rex-test.sock",
        "--background-opacity",
        "0.5",
    ]);
    let loaded = Settings::load(&path).unwrap();
    let handle = rune::App::new(AppSpec::new("Rex", (1024., 700.), placeholder, view)).handle();
    let ws = Workspace::new(options, loaded, path.clone(), handle, None);
    assert!((ws.background_opacity() - 0.5).abs() < 1e-6);

    let mut rt = runtime(ws);
    // Saving an unrelated setting must not overwrite the saved 0.75 with the launch override.
    rt.update(|s, _| {
        s.sidebar.toggle();
        s.save();
    });
    let on_disk = Settings::load(&path).unwrap();
    assert!(
        (on_disk.interface.background_opacity - 0.75).abs() < 1e-5,
        "unrelated save preserved saved 0.75"
    );
    assert!(
        (rt.state.background_opacity() - 0.5).abs() < 1e-5,
        "active launch keeps 0.5"
    );

    // Explicitly editing in Settings replaces the launch override and persists the new value.
    rt.update(|s, tx| s.change_background_opacity(-5, tx));
    assert!((rt.state.background_opacity() - 0.45).abs() < 1e-5);
    let on_disk = Settings::load(&path).unwrap();
    assert!(
        (on_disk.interface.background_opacity - 0.45).abs() < 1e-5,
        "editing in Settings persisted 0.45"
    );
}

#[test]
fn transparent_window_renders_exact_alpha_without_double_blending() {
    let (mut ws, _host) = tabbed_workspace("single");
    let (sender, _sent) = flume::unbounded();
    // Row 0: cols 0..6 explicit red bg (200,40,40), cols 6..12 inverse video, cols 12.. default bg.
    let output = b"\x1b[48;2;200;40;40m      \x1b[0;7m      \x1b[0m";
    framed_terminal(&mut ws, "block:a", &sender, output);
    ws.settings.interface.background_opacity = 0.5;
    ws.settings.interface.background_opacity_cells = false;
    ws.settings.pane_header = rex_rune::settings::PaneHeader::Hidden;

    let mut rt = Runtime::new(ws, view, (960., 600.), rune::Env::new(true, 1.0));
    rt.set_transparent(true);
    rt.set_srgb_blend(true);
    settle(&mut rt);
    rt.update(|s, _| {
        for t in s.terminals.values_mut() {
            t.draw_anyway(std::time::Instant::now() + std::time::Duration::from_secs(10));
        }
    });
    settle(&mut rt);

    let ground = palette().ground; // Midnight #001528
    let (bgra, w, _h) = render_cpu(&rt);

    // 1. Toolbar empty drag space sits on window ground: exact 0.5 alpha (128), NOT double-blended (191).
    let [dx, dy, dw, dh] = rect(&rt, "title-drag");
    let toolbar_px = premul_rgba(&bgra, w, (dx + dw / 2.) as u32, (dy + dh / 2.) as u32);
    assert_premul_rgb_near(toolbar_px, ground, 0.5, 4, "toolbar ground at 50%");

    // 2. Single-pane terminal default background area (empty lower half of grid): exact 0.5 alpha!
    let [gx, gy, gw, gh] = rect(&rt, "grid:block:a");
    let default_px = premul_rgba(&bgra, w, (gx + gw / 2.) as u32, (gy + gh * 0.75) as u32);
    assert_premul_rgb_near(default_px, ground, 0.5, 4, "single pane default bg at 50%");

    // 3. Explicit cell background with background_opacity_cells = false: OPAQUE red (alpha 255).
    let (cw, ch) = rt.state.metrics().cell;
    let red_x = (gx + cw * 2.5) as u32;
    let inv_x = (gx + cw * 8.5) as u32;
    let row0_y = (gy + ch * 0.5) as u32;
    let red_opaque = premul_rgba(&bgra, w, red_x, row0_y);
    assert_premul_rgb_near(
        red_opaque,
        0xc82828,
        1.0,
        4,
        "explicit cell bg opaque when background_opacity_cells is false",
    );

    // 4. Enable background_opacity_cells = true: explicit red cell becomes 50% translucent (NOT double-blended!),
    // while inverse video cell stays opaque (255).
    rt.update(|s, tx| {
        s.settings.interface.background_opacity_cells = true;
        tx.instant();
    });
    settle(&mut rt);
    let (bgra, w, _h) = render_cpu(&rt);
    let red_translucent = premul_rgba(&bgra, w, red_x, row0_y);
    assert_premul_rgb_near(
        red_translucent,
        0xc82828,
        0.5,
        4,
        "explicit cell bg translucent at exact 50% when background_opacity_cells is true",
    );
    let inv_px = premul_rgba(&bgra, w, inv_x, row0_y);
    assert_alpha_near(
        inv_px,
        255,
        2,
        "inverse video cell stays opaque even when background_opacity_cells is true",
    );

    // 5. Custom terminal theme background different from chrome ground (#336699 vs #001528):
    // pane body replaces ground via SrcAtop with exact 50% alpha and zero colour bleed.
    rt.update(|s, tx| {
        s.term_theme = Some(TerminalTheme {
            background: Some(0x336699),
            ..TerminalTheme::default()
        });
        tx.instant();
    });
    settle(&mut rt);
    let (bgra, w, _h) = render_cpu(&rt);
    let custom_bg_px = premul_rgba(&bgra, w, (gx + gw / 2.) as u32, (gy + gh * 0.75) as u32);
    assert_premul_rgb_near(
        custom_bg_px,
        0x336699,
        0.5,
        4,
        "mismatched terminal theme bg uses SrcAtop at exact 50%",
    );

    // 6. Sidebar in non-classic palette (Catppuccin Mocha: sidebar mantle != ground base):
    // sidebar background has exact mantle colour at 50% alpha (no double-blending).
    rt.update(|s, tx| {
        s.set_chrome(ChromeTheme::from_id("catppuccin_mocha"), tx);
        s.sidebar.set_open(true);
        tx.instant();
    });
    settle(&mut rt);
    let mocha_sidebar = palette().sidebar;
    assert_ne!(
        mocha_sidebar,
        palette().ground,
        "Catppuccin Mocha has distinct sidebar colour"
    );
    let (bgra, w, _h) = render_cpu(&rt);
    let [sx, sy, sw, sh] = rect(&rt, "sidebar");
    // Sample inside the sidebar's lower-left margin (outside panel rows).
    let sidebar_px = premul_rgba(&bgra, w, (sx + 4.) as u32, (sy + sh - 4.) as u32);
    assert_premul_rgb_near(
        sidebar_px,
        mocha_sidebar,
        0.5,
        4,
        "non-classic sidebar uses SrcAtop at exact 50%",
    );
    let _ = sw;

    // 7. Resetting to 100% opaque renders full alpha 255 everywhere.
    rt.update(|s, tx| s.reset_background_opacity(tx));
    rt.set_transparent(false);
    settle(&mut rt);
    let (bgra, w, _h) = render_cpu(&rt);
    let [dx, dy, dw, dh] = rect(&rt, "title-drag");
    let opaque_px = premul_rgba(&bgra, w, (dx + dw / 2.) as u32, (dy + dh / 2.) as u32);
    assert_alpha_near(opaque_px, 255, 1, "opaque window at 100%");
}

#[test]
fn floating_layer_stays_opaque_over_translucent_tiled_pane() {
    let (mut ws, _host) = tabbed_workspace("single");
    let (sender, _sent) = flume::unbounded();
    framed_terminal(&mut ws, "block:a", &sender, b"tiled");
    framed_terminal(&mut ws, "block:float", &sender, b"floating");
    // Add a floating layer in the centre of the window over the tiled pane.
    let view_model = ws.hosts[0].model.views.get_mut("s").unwrap();
    let floating_layer: Layer = serde_json::from_value(json!({
        "layer_id": "layer:float",
        "kind": "floating",
        "bounds": [0.25, 0.25, 0.5, 0.5],
        "layout": {"block_id": "block:float"},
        "blocks": [{"block_id": "block:float", "label": "float"}]
    }))
    .unwrap();
    view_model.windows[0].layers.push(floating_layer);
    ws.settings.interface.background_opacity = 0.5;
    ws.settings.pane_header = rex_rune::settings::PaneHeader::Hidden;

    let mut rt = Runtime::new(ws, view, (960., 600.), rune::Env::new(true, 1.0));
    rt.set_transparent(true);
    rt.set_srgb_blend(true);
    settle(&mut rt);
    rt.update(|s, _| {
        for t in s.terminals.values_mut() {
            t.draw_anyway(std::time::Instant::now() + std::time::Duration::from_secs(10));
        }
    });
    settle(&mut rt);

    let (bgra, w, _h) = render_cpu(&rt);
    // Tiled pane corner outside the floating layer is 50% translucent.
    let [tx, ty, _, th] = rect(&rt, "grid:block:a");
    let tiled_px = premul_rgba(&bgra, w, (tx + 12.) as u32, (ty + th - 12.) as u32);
    assert_alpha_near(tiled_px, 128, 4, "tiled pane behind floating layer at 50%");

    // Floating pane interior stays opaque (255) so tiled text never bleeds through.
    let [fx, fy, fw, fh] = rect(&rt, "grid:block:float");
    let float_px = premul_rgba(&bgra, w, (fx + fw / 2.) as u32, (fy + fh * 0.75) as u32);
    assert_alpha_near(
        float_px,
        255,
        2,
        "floating layer stays opaque over tiled pane",
    );
}
