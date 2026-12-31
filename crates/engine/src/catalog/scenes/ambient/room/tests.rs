use super::*;
use crate::studio::{
    ambient::{Grid, WIDTH},
    layout::Cell,
};
use std::sync::{Arc, atomic::AtomicBool};

const AREA: Area = Area([5, 20, 90, 80]);

fn request() -> Request {
    Request {
        display: Display::Default,
        region: AREA.0,
        rate: Rate::FIVE,
        spatial: true,
        tuning: Tuning::default(),
    }
}

fn layout(columns: u16) -> Layout {
    Layout {
        frames: true,
        rows: 1,
        cols: columns as u8,
        cells: (0..columns)
            .map(|i| Cell {
                id: i,
                region: 5,
                key: None,
                groups: 0,
                bounds: [2 * i + 1, 1, 2, 2],
                leds: Vec::new(),
            })
            .collect(),
        size: [columns * 2, 2],
        key_span: None,
        horizontal_key_span: None,
        outline: 0,
        design_size: 4096,
    }
}

fn grid() -> Batch {
    Batch::synthetic(
        0,
        AREA,
        Grid(std::array::from_fn(|i| {
            if i % WIDTH < WIDTH / 2 {
                [240, 10, 20]
            } else {
                [0, 50, 70]
            }
        })),
    )
}

#[test]
fn one_batch_serves_distinct_room_layouts_and_duplicate_models() -> Result<()> {
    let mut sampler = Sampler::plan(request(), &[&layout(1), &layout(2), &layout(2)])?;
    let mut first = grid();
    assert_eq!(
        sampler.sample_in(1, &mut first)?,
        Some(vec![[240, 10, 20], [0, 50, 70]])
    );
    // A second lamp gets the first batch even when its own fixture is empty.
    let mut next = Batch {
        now: first.now,
        ..Default::default()
    };
    assert_eq!(sampler.sample_in(0, &mut next)?, Some(vec![[120, 30, 45]]));
    assert_eq!(
        sampler.sample_in(2, &mut next)?,
        Some(vec![[240, 10, 20], [0, 50, 70]])
    );
    next.advance(Rate::FIVE.interval());
    // A failed read permanently retires this explicit grant.
    assert!(sampler.sample_in(1, &mut next).is_err());
    assert!(sampler.sample_in(0, &mut grid()).is_err());
    Ok(())
}

#[test]
fn uniform_uses_one_projection_and_no_sample_survives_revocation() -> Result<()> {
    let mut sampler = Sampler::plan(
        Request {
            spatial: false,
            ..request()
        },
        &[&layout(12), &layout(4)],
    )?;
    let mut batch = grid();
    assert_eq!(
        sampler.sample_in(1, &mut batch)?,
        Some(vec![[120, 30, 45]; 4])
    );
    let Program::Layers(t) = &sampler.source else {
        unreachable!()
    };
    assert_eq!(t.layers.len(), 1);
    let loaded: Timeline = serde_json::from_slice(&serde_json::to_vec(t)?)?;
    assert!(!loaded.layers[0].has_screen_data());
    let revoked = Arc::new(AtomicBool::new(true));
    assert!(
        crate::catalog::scenes::with_management(&revoked, || sampler.sample_in(0, &mut batch))
            .is_err()
    );
    assert!(sampler.sample_in(0, &mut batch).is_err());
    Ok(())
}

#[test]
fn malformed_regions_cells_indices_and_incompatible_limits_are_rejected() {
    let mut bad = layout(1);
    bad.cells[0].id = 1;
    for map in [bad, layout(0), layout(241)] {
        assert!(Sampler::plan(request(), &[&map]).is_err());
    }
    let single = layout(1);
    for settings in [
        Request {
            region: [0, 100, 100, 50],
            ..request()
        },
        Request {
            rate: Rate::new(MAX_FPS + 1),
            ..request()
        },
        Request {
            tuning: Tuning {
                brightness: 201,
                ..Default::default()
            },
            ..request()
        },
    ] {
        assert!(Sampler::plan(settings, &[&single]).is_err());
    }
    assert!(Sampler::plan(request(), &[]).is_err());
    assert!(Sampler::plan(request(), &[&single; MAX_LIGHTS + 1]).is_err());
    let mut sampler = Sampler::plan(request(), &[&single; MAX_LIGHTS]).unwrap();
    assert!(sampler.sample_in(MAX_LIGHTS, &mut grid()).is_err());
    assert!(sampler.sample_in(0, &mut grid()).is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn portal_revocation_discards_all_colors_instead_of_freezing_them() -> Result<()> {
    let mut sampler = Sampler::plan(
        Request {
            display: Display::Wayland {
                remember: false,
                stop_on_idle: true,
            },
            ..request()
        },
        &[&layout(1), &layout(2)],
    )?;
    let mut batch = Batch::default();
    let (live, worker) = batch.pending(AREA, Rate::FIVE)?;
    let mut worker = worker.unwrap();
    sampler.live = Some(live);
    assert!(sampler.sample_in(0, &mut batch)?.is_none());
    worker.row(&[[240, 10, 20], [0, 50, 70]]);
    assert_eq!(
        sampler.sample_in(1, &mut batch)?,
        Some(vec![[240, 10, 20], [0, 50, 70]])
    );
    worker.fail("The desktop closed the session.");
    assert!(sampler.sample_in(0, &mut batch).is_err());
    assert!(worker.stopped());
    assert!(sampler.sample_in(1, &mut batch).is_err());
    Ok(())
}
