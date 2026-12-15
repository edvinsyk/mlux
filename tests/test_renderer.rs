//! Renderer orchestration integration tests.
//!
//! These tests call `fork()` internally, which is unsafe in multi-threaded
//! processes. We use `harness = false` to avoid the test runner's thread pool
//! and run each test sequentially in a single thread.

use mlux::compile::FontCache;
use mlux::frame::VisibleTiles;
use mlux::log::LogBuffer;
use mlux::pipeline::{BuildParams, build_tiled_document};
use mlux::renderer::{build_dump, build_renderer, build_renderer_blocking};

const DEFAULT_SIDEBAR_WIDTH_PT: f64 = 40.0;

fn test_fork_render_matches_local() {
    let md = "# Hello\n\nSome **bold** text.\n\n- Item 1\n- Item 2\n";
    let font_cache: &'static FontCache = Box::leak(Box::new(FontCache::new()));

    let params = BuildParams {
        theme_spec: "catppuccin".into(),
        detected_light: false,
        markdown: md.into(),
        base_dir: None,
        file_path: None,
        width_pt: 400.0,
        sidebar_width_pt: DEFAULT_SIDEBAR_WIDTH_PT,
        tile_height_pt: 500.0,
        ppi: 144.0,
        scale: 1.0,
        fonts: font_cache,
        allow_remote_images: false,
        fast_png: false,
    };

    // Local render
    let local_doc = build_tiled_document(&params).unwrap();
    let local_meta = local_doc.metadata();

    // Fork render (throwaway log buffer -- forwarded logs not inspected here)
    let log_buf = LogBuffer::new(1024);
    let (fork_meta, mut renderer, mut _child) =
        build_renderer_blocking(&params, true, &log_buf).unwrap();

    // Metadata should match
    assert_eq!(fork_meta.tile_count, local_meta.tile_count);
    assert_eq!(fork_meta.width_px, local_meta.width_px);
    assert_eq!(fork_meta.sidebar_width_px, local_meta.sidebar_width_px);
    assert_eq!(fork_meta.tile_height_px, local_meta.tile_height_px);
    assert_eq!(fork_meta.total_height_px, local_meta.total_height_px);
    assert_eq!(fork_meta.visual_lines.len(), local_meta.visual_lines.len());

    // Rendered tiles should match
    for i in 0..fork_meta.tile_count {
        let fork_pngs = renderer.render_tile_pair(i).unwrap();
        let local_pngs = local_doc.render_tile_pair(i).unwrap();
        assert_eq!(
            fork_pngs.content, local_pngs.content,
            "content tile {i} should match"
        );
        assert_eq!(
            fork_pngs.sidebar, local_pngs.sidebar,
            "sidebar tile {i} should match"
        );
    }
    renderer.shutdown();
}

fn test_fork_render_metadata_methods() {
    let md = "# Title\n\nParagraph.\n";
    let font_cache: &'static FontCache = Box::leak(Box::new(FontCache::new()));

    let params = BuildParams {
        theme_spec: "catppuccin".into(),
        detected_light: false,
        markdown: md.into(),
        base_dir: None,
        file_path: None,
        width_pt: 400.0,
        sidebar_width_pt: DEFAULT_SIDEBAR_WIDTH_PT,
        tile_height_pt: 500.0,
        ppi: 144.0,
        scale: 1.0,
        fonts: font_cache,
        allow_remote_images: false,
        fast_png: false,
    };

    // Throwaway log buffer -- forwarded logs not inspected here
    let log_buf = LogBuffer::new(1024);
    let (meta, _renderer, mut _child) = build_renderer_blocking(&params, true, &log_buf).unwrap();

    // DocumentMeta methods should work
    assert!(meta.tile_count > 0);
    assert!(meta.total_height_px > 0);
    assert_eq!(meta.max_scroll(meta.total_height_px), 0);
    assert!(meta.max_scroll(100) > 0 || meta.total_height_px <= 100);

    let visible = meta.visible_tiles(0, 100);
    match visible {
        VisibleTiles::Single { idx, src_y, .. } => {
            assert_eq!(idx, 0);
            assert_eq!(src_y, 0);
        }
        VisibleTiles::Split { top_idx, .. } => {
            assert_eq!(top_idx, 0);
        }
    }
}

fn test_params(font_cache: &'static FontCache) -> BuildParams {
    BuildParams {
        theme_spec: "auto".into(),
        detected_light: false,
        markdown: "# Hello\n".into(),
        base_dir: None,
        file_path: None,
        width_pt: 400.0,
        sidebar_width_pt: 40.0,
        tile_height_pt: 500.0,
        ppi: 144.0,
        scale: 1.0,
        fonts: font_cache,
        allow_remote_images: false,
        fast_png: false,
    }
}

fn test_fork_renderer_build_error_propagated() {
    let font_cache: &'static FontCache = Box::leak(Box::new(FontCache::new()));
    let params = BuildParams {
        theme_spec: "nonexistent-theme-for-test".into(),
        ..test_params(font_cache)
    };

    // Throwaway log buffer -- forwarded logs not inspected here
    let log_buf = LogBuffer::new(1024);
    let (mut renderer, mut _child) = build_renderer(&params, true, &log_buf).unwrap();
    match renderer.wait_for_meta() {
        Ok(_) => panic!("expected build error, got Ok"),
        Err(err) => {
            let msg = format!("{err:#}");
            assert!(
                msg.contains("child build error"),
                "expected 'child build error' in: {msg}"
            );
        }
    }
}

fn test_fork_dump_build_error_exit_code() {
    let font_cache: &'static FontCache = Box::leak(Box::new(FontCache::new()));
    let params = BuildParams {
        theme_spec: "nonexistent-theme-for-test".into(),
        ..test_params(font_cache)
    };

    // Throwaway log buffer -- forwarded logs not inspected here
    let log_buf = LogBuffer::new(1024);
    let mut child = build_dump(&params, true, &log_buf).unwrap();
    let code = child.wait().unwrap();
    assert_ne!(code, 0, "fork_dump should exit non-zero on build failure");
}

fn test_fork_renderer_logs_forwarded(log_buf: &LogBuffer) {
    let font_cache: &'static FontCache = Box::leak(Box::new(FontCache::new()));

    // Include a broken image reference to ensure the child emits a log::warn
    // during image loading (the file won't exist → warning logged).
    let params = BuildParams {
        theme_spec: "catppuccin".into(),
        detected_light: false,
        markdown: "# Hello\n\n![broken](nonexistent.png)\n".into(),
        base_dir: Some(std::path::PathBuf::from(".")),
        file_path: None,
        width_pt: 400.0,
        sidebar_width_pt: DEFAULT_SIDEBAR_WIDTH_PT,
        tile_height_pt: 500.0,
        ppi: 144.0,
        scale: 1.0,
        fonts: font_cache,
        allow_remote_images: false,
        fast_png: false,
    };

    // Drain any pre-existing entries so we only check what this test produces.
    log_buf.drain();

    let (meta, mut renderer, mut _child) = build_renderer_blocking(&params, true, log_buf).unwrap();

    // Render a tile to trigger more IPC exchanges
    assert!(meta.tile_count > 0);
    let _pngs = renderer.render_tile_pair(0).unwrap();
    renderer.shutdown();

    // The child process produces log entries during pipeline init (theme
    // resolution, font setup, compilation). Verify they were forwarded.
    let entries = log_buf.entries();
    assert!(
        !entries.is_empty(),
        "expected child logs to be forwarded to parent LogBuffer"
    );
}

fn editor_params() -> BuildParams {
    BuildParams {
        markdown: "# Draft\n\nInitial paragraph.\n".into(),
        ppi: 96.,
        fast_png: true,
        tile_height_pt: 160.,
        ..test_params(Box::leak(Box::new(FontCache::new())))
    }
}

fn test_incremental_rebuild(log: &LogBuffer) {
    use mlux::frame::HighlightSpec;
    let mut params = editor_params();
    let dir = tempfile::tempdir().unwrap();
    params.base_dir = Some(dir.path().into());
    let path = dir.path().join("figure.svg");
    let (_, mut live, _child) = build_renderer_blocking(&params, false, log).unwrap();
    let spec = HighlightSpec {
        target_ranges: vec![0..100_000],
        active_ranges: vec![],
    };
    for text in [
        "# Draft\n\nUpdated paragraph.\n",
        "# Ångström\n\nUpdated **paragraph**.\n\n- One\n- Two\n\n$x^2$\n",
        "# 日本語\n\nUpdated **paragraph**.\n\n- One\n- Two\n\n$x^2$\n",
        "",
        "# Draft\n\nInitial paragraph.\n",
    ] {
        // Simulate prefetch left in the pipe by the previous viewport.
        live.send_render_tile(0).unwrap();
        live.send_find_rects(0, &spec).unwrap();
        live.rebuild(text).unwrap();
        let warm = live.wait_for_meta().unwrap();
        params.markdown = text.into();
        let (cold, mut fresh, _fresh_child) = build_renderer_blocking(&params, false, log).unwrap();
        let encode = |meta: &mlux::frame::DocumentMeta| {
            bincode::serde::encode_to_vec(meta, bincode::config::standard()).unwrap()
        };
        assert!(
            encode(&warm) == encode(&cold),
            "metadata differs for {text:?}"
        );
        for i in 0..cold.tile_count {
            let a = live.render_tile_pair(i).unwrap();
            let b = fresh.render_tile_pair(i).unwrap();
            assert!(
                a.content == b.content && a.sidebar == b.sidebar,
                "tile {i} differs for {text:?}"
            );
            let a = live.find_highlight_rects(i, &spec).unwrap();
            let b = fresh.find_highlight_rects(i, &spec).unwrap();
            assert_eq!(
                serde_json::to_value(a).unwrap(),
                serde_json::to_value(b).unwrap()
            );
        }
    }
    // Identical Typst source, different bytes at the same virtual path.
    params.markdown = "![figure](figure.svg)".into();
    let mut previous = None;
    for color in ["red", "blue"] {
        std::fs::write(&path, format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><rect width="32" height="32" fill="{color}"/></svg>"#)).unwrap();
        live.rebuild(&params.markdown).unwrap();
        let warm = live.wait_for_meta().unwrap();
        let (cold, _fresh, _child) = build_renderer_blocking(&params, false, log).unwrap();
        assert_eq!(cold.tile_hashes, warm.tile_hashes);
        assert_ne!(previous.as_ref(), Some(&warm.tile_hashes));
        previous = Some(warm.tile_hashes);
    }
    live.shutdown();
}

// Opt in with MLUX_BENCH_REBUILD=1 cargo test --test test_renderer.
// Measure the parent-visible cost including prescan, IPC and tile hashes.
// Compare the exact same revisions, excluding rasterization and font discovery.
fn benchmark_rebuild(log: &LogBuffer) {
    use std::time::Instant;
    let mut params = editor_params();
    let doc: String = (0..100).map(|i| format!(
        "## Section {i}\n\nThis paragraph describes **working conditions** in occupation {i}. Workers report different levels of autonomy, physical demands and time pressure.\n\n"
    )).collect();
    params.markdown = doc.clone();
    let (_, mut live, _child) = build_renderer_blocking(&params, false, log).unwrap();
    let mut cold = Vec::new();
    let mut warm = Vec::new();
    for i in 0..9 {
        params.markdown = doc.replace("occupation 50.", &format!("occupation 5{i}."));
        let start = Instant::now();
        live.rebuild(&params.markdown).unwrap();
        let updated = live.wait_for_meta().unwrap();
        let elapsed = start.elapsed();
        let start = Instant::now();
        let (fresh, _renderer, _fresh_child) =
            build_renderer_blocking(&params, false, log).unwrap();
        let full = start.elapsed();
        assert_eq!(fresh.tile_hashes, updated.tile_hashes);
        if i > 0 {
            warm.push(elapsed);
            cold.push(full);
        }
    }
    cold.sort();
    warm.sort();
    let median = |times: &[std::time::Duration]| (times[3] + times[4]).as_secs_f64() * 500.;
    eprintln!(
        "{} bytes, 8 edits: fresh {:.1} ms, incremental {:.1} ms (median)",
        doc.len(),
        median(&cold),
        median(&warm)
    );
}

fn main() {
    // Initialize the global logger so that child processes inherit it via fork
    // COW. The returned LogBuffer shares the same Arc as RingLog's internal
    // buffer, which is required for log forwarding to work.
    let log_buffer = mlux::log::init(true, None);

    if std::env::var_os("MLUX_BENCH_REBUILD").is_some() {
        benchmark_rebuild(&log_buffer);
        return;
    }
    eprint!("test test_renderer::test_incremental_rebuild ... ");
    test_incremental_rebuild(&log_buffer);
    eprintln!("ok");

    eprint!("test test_renderer::test_fork_render_matches_local ... ");
    test_fork_render_matches_local();
    eprintln!("ok");

    eprint!("test test_renderer::test_fork_render_metadata_methods ... ");
    test_fork_render_metadata_methods();
    eprintln!("ok");

    eprint!("test test_renderer::test_fork_renderer_build_error_propagated ... ");
    test_fork_renderer_build_error_propagated();
    eprintln!("ok");

    eprint!("test test_renderer::test_fork_dump_build_error_exit_code ... ");
    test_fork_dump_build_error_exit_code();
    eprintln!("ok");

    eprint!("test test_renderer::test_fork_renderer_logs_forwarded ... ");
    test_fork_renderer_logs_forwarded(&log_buffer);
    eprintln!("ok");
}
