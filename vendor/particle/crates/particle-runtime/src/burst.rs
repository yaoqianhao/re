use particle_core::BurstSettings;
use std::io;

const MAX_EVENTS_PER_UPDATE: u64 = 4096;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BurstEvent {
    pub count: u32,
    pub offset: f64,
    pub ordinal: u64,
    pub module_index: usize,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct BurstState {
    elapsed: f64,
    next: u64,
}

impl BurstState {
    pub(crate) fn update(
        &mut self,
        settings: BurstSettings,
        seed: u64,
        emitter_index: usize,
        module_index: usize,
        dt: f32,
        events: &mut Vec<BurstEvent>,
    ) -> io::Result<u32> {
        if !dt.is_finite() || dt < 0.0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid burst time step",
            ));
        }
        let end = self.elapsed + f64::from(dt);
        let mut next = self.next;
        let mut total = 0u32;
        let mut processed = 0;
        let mut pending = Vec::new();
        while (settings.repeat_count == 0 || next < u64::from(settings.repeat_count))
            && f64::from(settings.delay) + next as f64 * f64::from(settings.interval) <= end
        {
            processed += 1;
            if processed > MAX_EVENTS_PER_UPDATE {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "burst event budget exceeded in one update",
                ));
            }
            let key = seed
                ^ (emitter_index as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
                ^ (module_index as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9)
                ^ next.wrapping_mul(0x94d0_49bb_1331_11eb);
            let random = mix(key);
            let chance = (random >> 40) as f32 / (1_u32 << 24) as f32;
            if chance < settings.probability {
                let width = u64::from(settings.count_max - settings.count_min) + 1;
                let count = settings.count_min + (mix(random) % width) as u32;
                total = total.checked_add(count).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "burst particle count overflow")
                })?;
                if count > 0 {
                    let event_time =
                        f64::from(settings.delay) + next as f64 * f64::from(settings.interval);
                    pending.push(BurstEvent {
                        count,
                        offset: (event_time - self.elapsed).max(0.0),
                        ordinal: next,
                        module_index,
                    });
                }
            }
            next += 1;
        }
        self.elapsed = end;
        self.next = next;
        events.extend(pending);
        Ok(total)
    }
}

fn mix(value: u64) -> u64 {
    let mut value = value.wrapping_add(0x9e37_79b9_7f4a_7c15);
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> BurstSettings {
        BurstSettings {
            count_min: 2,
            count_max: 5,
            delay: 0.1,
            interval: 0.2,
            repeat_count: 3,
            probability: 1.0,
        }
    }

    #[test]
    fn delay_repeats_and_random_counts_are_reproducible_across_frame_splits() {
        let mut whole = BurstState::default();
        let mut split = BurstState::default();
        let mut all_events = Vec::new();
        let mut split_events = Vec::new();
        let all = whole
            .update(settings(), 42, 0, 0, 0.75, &mut all_events)
            .unwrap();
        assert_eq!(
            split
                .update(settings(), 42, 0, 0, 0.05, &mut split_events)
                .unwrap(),
            0
        );
        let first = split
            .update(settings(), 42, 0, 0, 0.1, &mut split_events)
            .unwrap();
        let rest = split
            .update(settings(), 42, 0, 0, 0.6, &mut split_events)
            .unwrap();
        assert!((2..=5).contains(&first));
        assert_eq!(all, first + rest);
        assert_eq!(
            all_events
                .iter()
                .map(|event| event.count)
                .collect::<Vec<_>>(),
            split_events
                .iter()
                .map(|event| event.count)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            split
                .update(settings(), 42, 0, 0, 1.0, &mut split_events)
                .unwrap(),
            0
        );
    }

    #[test]
    fn probability_and_budget_are_enforced_without_advancing_on_error() {
        let mut disabled = settings();
        disabled.probability = 0.0;
        assert_eq!(
            BurstState::default()
                .update(disabled, 1, 0, 0, 1.0, &mut Vec::new())
                .unwrap(),
            0
        );
        let mut infinite = settings();
        infinite.delay = 0.0;
        infinite.interval = 0.001;
        infinite.repeat_count = 0;
        let mut state = BurstState::default();
        let mut events = Vec::new();
        assert!(state.update(infinite, 1, 0, 0, 10.0, &mut events).is_err());
        assert!(events.is_empty());
        assert!(state.update(infinite, 1, 0, 0, 0.01, &mut events).unwrap() > 0);
    }

    #[test]
    fn zero_seed_does_not_force_the_first_probability_check_to_succeed() {
        let mut burst = settings();
        burst.probability = 0.5;
        burst.repeat_count = 1;
        assert_eq!(
            BurstState::default()
                .update(burst, 0, 0, 0, 1.0, &mut Vec::new())
                .unwrap(),
            0
        );
    }
}
