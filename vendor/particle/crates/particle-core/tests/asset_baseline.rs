use particle_core::{load_effect, save_effect, EmitterSourceKind, ForceRegionKind, SplineMotion};
use std::path::Path;

#[test]
fn representative_assets_load_save_and_reload_without_semantic_changes() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures");
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let temporary = std::env::temp_dir().join(format!(
        "particle-asset-baseline-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir(&temporary).unwrap();

    for name in [
        "legacy_sprite_burst.ron",
        "preview_features.ron",
        "beam_distortion.ron",
    ] {
        let source = fixtures.join(name);
        let original = std::fs::read(&source).unwrap();
        let effect = load_effect(&source).unwrap();
        match name {
            "legacy_sprite_burst.ron" => {
                assert_eq!(effect.seed, 7);
                assert_eq!(effect.emitters[0].renderers[0].kind, "sprite");
                assert_eq!(effect.emitters[0].modules[0].parameters["count"], 24.0);
            }
            "preview_features.ron" => {
                let emitter = &effect.emitters[0];
                assert_eq!(emitter.source.kind, EmitterSourceKind::Mesh);
                assert_eq!(
                    emitter.modules[2].force_region.as_ref().unwrap().kind,
                    ForceRegionKind::Sphere
                );
                assert_eq!(emitter.wormholes[0].id, "portal");
                assert_eq!(
                    emitter.spline.as_ref().unwrap().motion,
                    SplineMotion::Strict
                );
                assert_eq!(emitter.mesh_reconstruction.as_ref().unwrap().duration, 2.0);
                assert_eq!(effect.weapon_trail.as_ref().unwrap().lifetime, 0.5);
            }
            "beam_distortion.ron" => {
                assert_eq!(effect.emitters[0].beam_groups[0].points, 17);
                assert_eq!(effect.distortion_layers[0].strength, 24.0);
            }
            _ => unreachable!(),
        }
        let saved = temporary.join(name);
        save_effect(&saved, &effect).unwrap();
        assert_eq!(load_effect(&saved).unwrap(), effect, "{name}");
        assert_eq!(std::fs::read(&source).unwrap(), original);
        std::fs::remove_file(saved).unwrap();
    }

    std::fs::remove_dir(temporary).unwrap();
}
