//! An opted-in Studio or Quick Effects player can darken its own image.
//! Bind to its physical arrival and token. Never open a second connection,
//! write stored brightness, start a player or carry a rule into the next one.
use super::*;

pub(super) struct Playback {
    unit: Unit,
    token: u64,
    pub(super) settings: Settings,
}

impl Playback {
    fn player<'a>(&self, scenes: &'a mut Bank) -> Option<&'a mut Player> {
        scenes.players.values_mut().find(|p| {
            p.token == self.token
                && p.link.pid == self.unit.pid
                && p.arrival == Some(self.unit)
                && p.game.is_none()
                && p.link.io.paired_receiver().is_none()
        })
    }
}

impl Request {
    /// Check before yielding an existing game session or changing any
    /// workflow. A queued playback edit cannot target a new player.
    pub fn current_scene(&self, scenes: &Bank, unit: Unit) -> bool {
        if !playback_only(self.pid) {
            return self.scene.is_none()
                && (!headset_effect(self.pid) || (self.pid == unit.pid && !unit.bluetooth));
        }
        self.pid == unit.pid
            && !unit.bluetooth
            && self.scene.is_some_and(|token| {
                token != 0
                    && scenes.players.values().any(|p| {
                        p.link.pid == self.pid
                            && p.token == token
                            && p.game.is_none()
                            && p.arrival == Some(unit)
                            && p.link.io.paired_receiver().is_none()
                    })
            })
    }
}

pub(super) fn set_scale(player: &mut Player, percent: u8) {
    if player.scale == percent {
        return;
    }
    if percent == 0 {
        // A quick wake must not re-open screen capture before the next tick.
        player.ambient.interrupt();
    }
    player.scale = percent;
    // The usual frame path verifies the controller and restore receipt
    // before the first dark or resumed row, even on a static picture.
    player.verified = Instant::now() - Duration::from_secs(1);
}

impl Rules {
    pub(super) fn change_playback(
        &mut self,
        r: Request,
        scenes: &mut Bank,
        activity: Activity,
    ) -> Result<()> {
        let pid = r.pid;
        let token = r
            .scene
            .filter(|&v| v != 0)
            .context("The active lighting rule changed")?;
        let unit = super::super::lighting_arrival(pid)
            .filter(|u| !u.bluetooth && u.pid == pid)
            .context("Lighting connection changed")?;
        ensure!(
            playback_only(pid) && same_arrival(pid, Some(unit)),
            "Lighting connection changed"
        );
        require_device_management(pid)?;
        let previous = self.playback.get(&pid);
        ensure!(
            previous.is_none_or(|p| p.unit == unit && p.token == token),
            "The active lighting rule changed"
        );
        let Some(settings) = r.target else {
            ensure!(previous.is_some(), "The active lighting rule changed");
            self.release_playback(Some(pid), scenes);
            return Ok(());
        };
        let opts = transient_options(pid, &settings, activity)?;
        let rule = Playback {
            unit,
            token,
            settings,
        };
        let player = rule
            .player(scenes)
            .context("The lighting target changed.")?;
        player.check_arrival()?;
        set_scale(player, opts.percent(activity, false));
        self.playback.insert(pid, rule);
        Ok(())
    }

    pub(super) fn release_playback(&mut self, pid: Option<u16>, scenes: &mut Bank) {
        for (_, rule) in self
            .playback
            .extract_if(.., |&id, _| pid.is_none_or(|p| p == id))
        {
            if let Some(player) = rule.player(scenes) {
                set_scale(player, 100);
            }
        }
    }

    pub(super) fn advance_playback(
        &mut self,
        scenes: &mut Bank,
        signal: Activity,
        event: Update,
    ) -> Result<()> {
        if event != Update::Desktop {
            return Ok(());
        }
        let mut error = None;
        self.playback.retain(|&id, r| {
            let Some(player) = r.player(scenes) else {
                return false;
            };
            if let Err(e) = player
                .check_arrival()
                .and_then(|()| require_device_management(id))
            {
                player.ambient.interrupt();
                error = Some(e);
                return false;
            }
            if let Err(e) = r.settings.options.check(signal) {
                player.ambient.interrupt();
                set_scale(player, 100);
                error = Some(e);
                return false;
            }
            set_scale(player, r.settings.options.percent(signal, false));
            true
        });
        error.map_or(Ok(()), Err)
    }
}

#[cfg(test)]
pub(in crate::catalog::scenes) fn exercise_playback(unit: Unit, scenes: &mut Bank) -> Result<()> {
    Scope::Device(unit).run(|| {
        let pid = unit.pid;
        let token = 1;
        let mut rules = Rules::default();
        let signal = |idle, off| Activity {
            idle: Some(Duration::from_secs(idle)),
            display_off: Some(off),
            pointer: None,
        };
        let opts = Options {
            minutes: idle_range(pid).map(|(lo, _)| lo),
            display: true,
            ..Default::default()
        };
        let mut request = Request {
            pid,
            scene: Some(token),
            target: Some(Settings {
                profile: "USB".into(),
                slot: None,
                options: opts,
            }),
        };
        assert!(request.current_scene(scenes, unit));
        assert!(playback_only(pid) && !candidate(pid));
        assert!(
            rules
                .change_playback(request.clone(), &mut Bank::default(), signal(0, true))
                .is_err()
        );
        for scene in [None, Some(0), Some(2)] {
            let stale = Request {
                scene,
                ..request.clone()
            };
            assert!(!stale.current_scene(scenes, unit));
            assert!(
                rules
                    .change_playback(stale, scenes, signal(0, true))
                    .is_err()
            );
        }
        let other = Unit::new(pid, b"replacement", 2);
        assert!(!request.current_scene(scenes, other));
        Scope::Device(other).run(|| {
            assert!(
                rules
                    .change_playback(request.clone(), scenes, signal(0, true))
                    .is_err()
            );
        });
        assert!(!rules.has_session(pid));
        rules.change_playback(request.clone(), scenes, signal(0, true))?;
        assert_eq!(rules.status()[&pid].options, opts);
        scenes.tick()?;
        let limit = u64::from(opts.minutes.unwrap_or(0)) * 60;
        if opts.minutes.is_some() {
            rules.advance(
                scenes,
                signal(limit, false),
                Instant::now(),
                Update::Desktop,
            )?;
            assert_eq!(scenes.players.values().next().unwrap().scale, 0);
        }
        // A key or pointer event wakes an idle desktop. A dark display wins.
        rules.advance(scenes, signal(0, true), Instant::now(), Update::Desktop)?;
        assert_eq!(scenes.players.values().next().unwrap().scale, 0);
        rules.advance(scenes, signal(0, false), Instant::now(), Update::Desktop)?;
        scenes.tick()?;
        assert_eq!(scenes.players.values().next().unwrap().scale, 100);
        // An unreadable desktop must not leave a dark player under a
        // discarded rule. Restore scaling only on the exact same session.
        rules.advance(scenes, signal(0, true), Instant::now(), Update::Desktop)?;
        assert!(
            rules
                .advance(scenes, Activity::default(), Instant::now(), Update::Desktop)
                .is_err()
        );
        assert_eq!(scenes.players.values().next().unwrap().scale, 100);
        assert!(!rules.has_session(pid));
        rules.change_playback(request.clone(), scenes, signal(0, false))?;
        scenes.players.values_mut().next().unwrap().token += 1;
        rules.advance(scenes, signal(0, true), Instant::now(), Update::Desktop)?;
        assert!(!rules.has_session(pid));
        assert_eq!(scenes.players.values().next().unwrap().scale, 100);
        scenes.players.values_mut().next().unwrap().token = token;
        rules.change_playback(request.clone(), scenes, signal(0, false))?;
        request.target = None;
        let stale = Request {
            scene: Some(2),
            ..request.clone()
        };
        assert!(
            rules
                .change_playback(stale, scenes, Activity::default())
                .is_err()
        );
        assert!(rules.has_session(pid));
        rules.change_playback(request, scenes, Activity::default())?;
        assert!(!rules.has_session(pid));
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_rules_never_turn_a_stored_level_into_a_live_channel() {
        let routes = PRODUCTS
            .keys()
            .copied()
            .filter(|&pid| playback_only(pid))
            .collect::<BTreeSet<_>>();
        assert_eq!(
            routes,
            [
                0x055a, 0x055c, 0x0568, 0x059f, 0x05ad, 0x05b6, 0x05b9, 0x1013
            ]
            .into()
        );
        for pid in routes {
            assert!(display_rule_defined(pid));
            assert!(!candidate(pid) && !idle_fallback(pid));
            assert_eq!(idle_range(pid).is_some(), !matches!(pid, 0x055a | 0x05b6));
        }
    }
}
