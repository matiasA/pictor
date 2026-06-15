use agent_editor_core::command::{AdjustmentEffect, LayerKindTag};
use agent_editor_core::{Command, Engine, LayerRef, Rgba};
use agent_editor_core::document::Rect;
use agent_editor_core::render::RenderOpts;

fn engine() -> Engine {
    Engine::new("test", 100, 80)
}

fn raster(name: &str, fill: Option<Rgba>) -> Command {
    Command::AddLayer {
        name: name.to_string(),
        kind: LayerKindTag::Raster,
        fill,
        width: None,
        height: None,
        content: None,
        effects: vec![],
        index: None,
    }
}

fn add_raster(e: &mut Engine, name: &str, fill: Rgba) {
    e.execute(raster(name, Some(fill))).unwrap();
}

fn adjustment(name: &str, effects: Vec<AdjustmentEffect>) -> Command {
    Command::AddLayer {
        name: name.to_string(),
        kind: LayerKindTag::Adjustment,
        fill: None,
        width: None,
        height: None,
        content: None,
        effects,
        index: None,
    }
}

fn rendered_red(e: &Engine) -> u8 {
    e.render(RenderOpts::Full).get_pixel(0, 0).0[0]
}

#[test]
fn add_and_describe() {
    let mut e = engine();
    add_raster(&mut e, "background", Rgba::WHITE);
    add_raster(&mut e, "shadow", Rgba::new(0, 0, 0, 128));

    let d = e.describe();
    assert_eq!(d.layers.len(), 2);
    assert_eq!(d.layers[0].name, "background");
    assert_eq!(d.layers[1].name, "shadow");
    assert_eq!(d.canvas.width, 100);
    assert!(d.layers[0].content_digest.is_some());
}

#[test]
fn layer_ref_by_name_and_ambiguity() {
    let mut e = engine();
    add_raster(&mut e, "background", Rgba::WHITE);
    add_raster(&mut e, "dup", Rgba::BLACK);
    add_raster(&mut e, "dup", Rgba::BLACK);

    // Resolve by name works for unique names.
    e.execute(Command::SetOpacity {
        target: LayerRef::Name("background".into()),
        opacity: 0.5,
    })
    .unwrap();
    assert!((e.document.layers[0].opacity - 0.5).abs() < 1e-6);

    // Ambiguous name is a structured error, not a panic.
    let err = e
        .execute(Command::SetOpacity { target: LayerRef::Name("dup".into()), opacity: 0.2 })
        .unwrap_err();
    let j = err.to_json();
    assert_eq!(j["error"], "ambiguous_layer");
    assert_eq!(j["count"], 2);
}

#[test]
fn missing_layer_lists_available() {
    let mut e = engine();
    add_raster(&mut e, "background", Rgba::WHITE);
    let err = e
        .execute(Command::RemoveLayer { target: LayerRef::Name("nope".into()) })
        .unwrap_err();
    let j = err.to_json();
    assert_eq!(j["error"], "layer_not_found");
    assert_eq!(j["available"][0], "background");
}

#[test]
fn undo_redo_roundtrip() {
    let mut e = engine();
    add_raster(&mut e, "background", Rgba::WHITE);
    add_raster(&mut e, "fg", Rgba::BLACK);
    assert_eq!(e.document.layers.len(), 2);

    e.undo().unwrap();
    assert_eq!(e.document.layers.len(), 1);
    e.undo().unwrap();
    assert_eq!(e.document.layers.len(), 0);
    assert!(e.undo().is_err());

    e.redo().unwrap();
    assert_eq!(e.document.layers.len(), 1);
    e.redo().unwrap();
    assert_eq!(e.document.layers.len(), 2);
    assert_eq!(e.document.layers[1].name, "fg");
}

#[test]
fn opacity_out_of_range_is_rejected() {
    let mut e = engine();
    add_raster(&mut e, "bg", Rgba::WHITE);
    let err = e
        .execute(Command::SetOpacity { target: "bg".into(), opacity: 1.5 })
        .unwrap_err();
    assert_eq!(err.to_json()["error"], "out_of_range");
    // document unchanged
    assert_eq!(e.document.layers[0].opacity, 1.0);
}

#[test]
fn reorder_and_undo() {
    let mut e = engine();
    add_raster(&mut e, "a", Rgba::WHITE);
    add_raster(&mut e, "b", Rgba::BLACK);
    add_raster(&mut e, "c", Rgba::new(1, 2, 3, 255));

    e.execute(Command::ReorderLayer { target: "c".into(), new_index: 0 }).unwrap();
    assert_eq!(e.document.layers[0].name, "c");

    e.undo().unwrap();
    let names: Vec<_> = e.document.layers.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, vec!["a", "b", "c"]);
}

#[test]
fn crop_shifts_bounds_and_canvas() {
    let mut e = engine();
    add_raster(&mut e, "bg", Rgba::WHITE);
    e.execute(Command::Crop { bounds: Rect::new(10, 10, 40, 30) }).unwrap();
    assert_eq!(e.document.canvas.width, 40);
    assert_eq!(e.document.canvas.height, 30);
    assert_eq!(e.document.layers[0].bounds.x, -10);

    e.undo().unwrap();
    assert_eq!(e.document.canvas.width, 100);
    assert_eq!(e.document.layers[0].bounds.x, 0);
}

#[test]
fn crop_out_of_bounds_rejected() {
    let mut e = engine();
    add_raster(&mut e, "bg", Rgba::WHITE);
    let err = e
        .execute(Command::Crop { bounds: Rect::new(0, 0, 200, 200) })
        .unwrap_err();
    assert_eq!(err.to_json()["error"], "out_of_bounds");
}

#[test]
fn resize_scales_layers() {
    let mut e = engine();
    add_raster(&mut e, "bg", Rgba::WHITE);
    e.execute(Command::Resize { width: 200, height: 160, filter: Default::default() }).unwrap();
    assert_eq!(e.document.canvas.width, 200);
    if let agent_editor_core::document::LayerKind::Raster(d) = &e.document.layers[0].kind {
        assert_eq!(d.image.width(), 200);
        assert_eq!(d.image.height(), 160);
    } else {
        panic!("expected raster");
    }
}

#[test]
fn adjust_bakes_and_is_reversible() {
    let mut e = engine();
    add_raster(&mut e, "bg", Rgba::new(100, 100, 100, 255));
    let before = digest(&e, 0);

    e.execute(Command::Adjust {
        target: "bg".into(),
        effects: vec![AdjustmentEffect::Brightness(0.5)],
    })
    .unwrap();
    let after = digest(&e, 0);
    assert_ne!(before, after, "adjust should change pixels");

    e.undo().unwrap();
    assert_eq!(before, digest(&e, 0), "undo should restore pixels");
}

#[test]
fn adjust_on_non_raster_errors() {
    let mut e = engine();
    e.execute(Command::AddLayer {
        name: "txt".into(),
        kind: LayerKindTag::Text,
        fill: None,
        width: None,
        height: None,
        content: Some("hi".into()),
        effects: vec![],
        index: None,
    })
    .unwrap();
    let err = e
        .execute(Command::Adjust {
            target: "txt".into(),
            effects: vec![AdjustmentEffect::Contrast(0.2)],
        })
        .unwrap_err();
    assert_eq!(err.to_json()["error"], "not_raster");
}

#[test]
fn batch_is_atomic() {
    let mut e = engine();
    add_raster(&mut e, "bg", Rgba::WHITE);
    let layers_before = e.document.layers.len();

    // Second command targets a nonexistent layer → whole batch must roll back.
    let err = e
        .execute_batch(vec![
            raster("new", None),
            Command::SetOpacity { target: "ghost".into(), opacity: 0.5 },
        ])
        .unwrap_err();
    assert_eq!(err.to_json()["error"], "layer_not_found");
    assert_eq!(e.document.layers.len(), layers_before, "batch must not partially apply");
}

#[test]
fn batch_succeeds_as_single_undo() {
    let mut e = engine();
    e.execute_batch(vec![raster("a", None), raster("b", None)]).unwrap();
    assert_eq!(e.document.layers.len(), 2);
    // One undo reverts the whole batch.
    e.undo().unwrap();
    assert_eq!(e.document.layers.len(), 0);
}

#[test]
fn command_json_roundtrip() {
    let cmd = Command::SetOpacity { target: LayerRef::Name("shadow".into()), opacity: 0.4 };
    let json = serde_json::to_value(&cmd).unwrap();
    assert_eq!(json["op"], "set_opacity");
    assert_eq!(json["target"], "shadow");
    let back: Command = serde_json::from_value(json).unwrap();
    matches!(back, Command::SetOpacity { .. });
}

#[test]
fn history_script_is_reproducible() {
    let mut e = engine();
    add_raster(&mut e, "bg", Rgba::WHITE);
    e.execute(Command::SetOpacity { target: "bg".into(), opacity: 0.5 }).unwrap();

    let script = e.script();
    let cmds: Vec<Command> = serde_json::from_value(script).unwrap();
    assert_eq!(cmds.len(), 2);

    // Replay into a fresh engine → identical layer state.
    let mut replay = engine();
    for c in cmds {
        replay.execute(c).unwrap();
    }
    assert_eq!(replay.document.layers.len(), 1);
    assert!((replay.document.layers[0].opacity - 0.5).abs() < 1e-6);
}

#[test]
fn render_produces_png() {
    let mut e = engine();
    add_raster(&mut e, "bg", Rgba::new(255, 0, 0, 255));
    let png = e.render_png(RenderOpts::Full).unwrap();
    assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));

    // Preview downscales.
    let prev = e.render(RenderOpts::Preview { max_dim: 50 });
    assert!(prev.width() <= 50 && prev.height() <= 50);
}

#[test]
fn metadata_annotation_does_not_dirty_render() {
    let mut e = engine();
    add_raster(&mut e, "bg", Rgba::WHITE);
    let out = e
        .execute(Command::SetMetadata {
            target: "bg".into(),
            key: "intent".into(),
            value: "character_shadow".into(),
        })
        .unwrap();
    assert!(!out.render_dirty);
    assert_eq!(e.document.layers[0].metadata["intent"], "character_shadow");
}

#[test]
fn adjustment_layer_affects_backdrop_nondestructively() {
    let mut e = engine();
    add_raster(&mut e, "bg", Rgba::new(120, 120, 120, 255));
    let before = rendered_red(&e);
    let bg_digest = digest(&e, 0);

    e.execute(adjustment("darken", vec![AdjustmentEffect::Brightness(-0.3)])).unwrap();
    let after = rendered_red(&e);
    assert!(after < before, "adjustment layer should darken the backdrop");

    // The underlying raster pixels were never touched.
    assert_eq!(bg_digest, digest(&e, 0), "adjustment must be non-destructive");
}

#[test]
fn adjustment_opacity_scales_strength() {
    let mut e = engine();
    add_raster(&mut e, "bg", Rgba::new(120, 120, 120, 255));
    let before = rendered_red(&e);

    e.execute(adjustment("darken", vec![AdjustmentEffect::Brightness(-0.5)])).unwrap();
    // opacity 0 ⇒ no effect
    e.execute(Command::SetOpacity { target: "darken".into(), opacity: 0.0 }).unwrap();
    assert_eq!(rendered_red(&e), before, "opacity 0 adjustment is a no-op");
}

#[test]
fn set_adjustments_is_reversible() {
    let mut e = engine();
    add_raster(&mut e, "bg", Rgba::new(120, 120, 120, 255));
    e.execute(adjustment("fx", vec![AdjustmentEffect::Brightness(-0.3)])).unwrap();
    let darkened = rendered_red(&e);

    e.execute(Command::SetAdjustments {
        target: "fx".into(),
        effects: vec![AdjustmentEffect::Brightness(0.3)],
    })
    .unwrap();
    assert!(rendered_red(&e) > darkened, "switched to brighten");

    e.undo().unwrap();
    assert_eq!(rendered_red(&e), darkened, "undo restores previous effects");
}

#[test]
fn set_adjustments_on_raster_errors() {
    let mut e = engine();
    add_raster(&mut e, "bg", Rgba::WHITE);
    let err = e
        .execute(Command::SetAdjustments {
            target: "bg".into(),
            effects: vec![AdjustmentEffect::Contrast(0.2)],
        })
        .unwrap_err();
    assert_eq!(err.to_json()["error"], "invalid_argument");
}

#[test]
fn adjustment_effects_visible_in_descriptor() {
    let mut e = engine();
    add_raster(&mut e, "bg", Rgba::WHITE);
    e.execute(adjustment("fx", vec![AdjustmentEffect::Saturation(0.4)])).unwrap();
    let d = e.describe();
    let fx = d.layers.iter().find(|l| l.name == "fx").unwrap();
    assert_eq!(fx.kind, "adjustment");
    assert!(fx.content_digest.is_none());
    assert!(fx.effects.as_ref().map(|v| v.len()).unwrap_or(0) == 1);
}

#[test]
fn remove_background_clears_edges_keeps_subject() {
    let mut e = Engine::new("t", 12, 12);
    e.execute(raster("bg", Some(Rgba::new(220, 30, 30, 255)))).unwrap(); // red fill
    // a green subject in the middle
    e.execute(Command::DrawRect {
        target: "bg".into(),
        rect: Rect::new(4, 4, 4, 4),
        color: Rgba::new(30, 200, 60, 255),
        fill: true,
    })
    .unwrap();

    let out = e
        .execute(Command::RemoveBackground { target: "bg".into(), color: None, tolerance: 0.12 })
        .unwrap();
    assert!(out.message.contains("erased"));

    let img = match &e.document.layers[0].kind {
        agent_editor_core::document::LayerKind::Raster(d) => &d.image,
        _ => panic!("not raster"),
    };
    // corners (background) became transparent
    assert_eq!(img.get_pixel(0, 0).0[3], 0);
    assert_eq!(img.get_pixel(11, 11).0[3], 0);
    // the green subject is preserved (opaque, still green)
    let c = img.get_pixel(5, 5).0;
    assert_eq!(c[3], 255);
    assert!(c[1] > c[0], "subject still green");
}

#[test]
fn remove_background_on_non_raster_errors() {
    let mut e = engine();
    e.execute(adjustment("fx", vec![AdjustmentEffect::Contrast(0.2)])).unwrap();
    let err = e
        .execute(Command::RemoveBackground { target: "fx".into(), color: None, tolerance: 0.1 })
        .unwrap_err();
    assert_eq!(err.to_json()["error"], "not_raster");
}

fn digest(e: &Engine, idx: usize) -> String {
    match &e.document.layers[idx].kind {
        agent_editor_core::document::LayerKind::Raster(d) => d.digest(),
        _ => panic!("not raster"),
    }
}
