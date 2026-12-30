//! Review a filtered Studio effect before sending it to a lamp or area.
use super::*;
use crate::wifi::scenes::{Review, Track};

pub(super) fn review(ui: &mut Ui, review: Review<'_>) {
    let (included, total) = review.counts();
    caption(
        ui,
        trf!(
            "Only global layers will play ({0} of {1} enabled). The saved effect stays unchanged.",
            included,
            total
        ),
    );
    for (name, selected) in review.layers() {
        ui.horizontal_wrapped(|ui| {
            caption(ui, if selected { tr("Play") } else { tr("Skipped") });
            ui.label(name);
        });
    }
}

pub(super) fn playing(ui: &mut Ui, track: &Track) {
    let label = track.effect().map_or(track.name(), |fx| tr(fx.label()));
    caption(
        ui,
        if track.current() {
            trf!("Playing “{0}”", label)
        } else {
            trf!(
                "Playing an earlier copy of “{0}”. Choose a saved effect to update playback.",
                track.name()
            )
        },
    );
}
