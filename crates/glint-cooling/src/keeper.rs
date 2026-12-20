//! Guards one device: against a controller that hangs, a pump that stalls and writes that fail.

use std::time::Instant;

use glint_core::device::Rpm;
use glint_core::types::{DUTY_DEADLINE, DUTY_RESEND};
use glint_core::{CoolingChannel, Duty, Role};

/// Readings of 0 RPM in a row after which a pump counts as stalled.
pub const STALL_READINGS: u32 = 5;
/// Failed writes in a row after which the device is started again, and after which glint gives up.
pub const RESTART_AFTER: u32 = 3;
pub const GIVE_UP_AFTER: u32 = 6;

/// What the device thread does after a failed write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovery {
    /// Write what [`Keeper::due`] returns next.
    Retry,
    /// Call [`glint_core::session::Session::resume`].
    Restart,
    /// Release the device, stop talking to it and tell the user. It then cools by itself.
    GiveUp,
}

/// A pump that does not turn. Tell the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stalled {
    pub channel: u8,
    pub name: String,
}

#[derive(Debug)]
struct Channel {
    info: CoolingChannel,
    /// What the device runs at, as far as known.
    written: Duty,
    /// Readings in a row in which a pump did not turn.
    still: u32,
}

/// Decides what a device thread writes and when.
#[derive(Debug)]
pub struct Keeper {
    channels: Vec<Channel>,
    posted: Vec<Duty>,
    posted_at: Instant,
    /// What [`Self::due`] returned last, until it is written or failed.
    pending: Vec<Duty>,
    /// When all channels were written together. `None` after a failure: the device may then run
    /// at anything, so all are due.
    all_written_at: Option<Instant>,
    failures: u32,
}

impl Keeper {
    /// Starts at 100 percent, as `init` left the device.
    pub fn new(channels: &[CoolingChannel], now: Instant) -> Self {
        let channel = |c: &CoolingChannel| Channel {
            info: c.clone(),
            written: Duty::full(c.id()),
            still: 0,
        };
        Self {
            channels: channels.iter().map(channel).collect(),
            posted: Vec::new(),
            posted_at: now,
            pending: Vec::new(),
            all_written_at: Some(now),
            failures: 0,
        }
    }

    /// The device knows its channels better now. What is known of the others stays, and new ones
    /// run at 100 percent.
    pub fn set_channels(&mut self, channels: &[CoolingChannel], now: Instant) {
        let known = std::mem::take(&mut self.channels);
        self.channels = Self::new(channels, now).channels;
        for channel in &mut self.channels {
            if let Some(old) = known.iter().find(|c| c.info == channel.info) {
                (channel.written, channel.still) = (old.written, old.still);
            }
        }
    }

    /// Takes fresh duties from the controller. A channel without one runs at 100 percent.
    pub fn post(&mut self, now: Instant, duties: Vec<Duty>) {
        self.posted = duties;
        self.posted_at = now;
    }

    /// Takes the speeds of every [`glint_core::types::CONTROL_PERIOD`], an empty list if they
    /// could not be read. A pump that reads 0 RPM or is missing [`STALL_READINGS`] times in a row
    /// is held at 100 percent until it turns again. Returns the pumps that stalled just now.
    pub fn observe(&mut self, speeds: &[Rpm]) -> Vec<Stalled> {
        let mut stalled = Vec::new();
        for channel in &mut self.channels {
            let id = channel.info.id();
            let turns = speeds.iter().any(|s| s.channel == id && s.rpm > 0);
            if turns || channel.info.role() != Role::Pump {
                channel.still = 0;
                continue;
            }
            channel.still = channel.still.saturating_add(1);
            if channel.still == STALL_READINGS {
                stalled.push(Stalled {
                    channel: id,
                    name: channel.info.name().into(),
                });
            }
        }
        stalled
    }

    /// Whether a pump counts as stalled, also after a restart of the device.
    pub fn stalled(&self, id: u8) -> bool {
        let mut channels = self.channels.iter();
        channels.any(|c| c.info.id() == id && c.still >= STALL_READINGS)
    }

    /// The duties to write now: changed ones, all of them every [`DUTY_RESEND`] and after a
    /// failure, and 100 percent once nothing was posted for [`DUTY_DEADLINE`]. Duties count as
    /// written only after [`Self::written`].
    pub fn due(&mut self, now: Instant) -> Option<Vec<Duty>> {
        let expired = now.saturating_duration_since(self.posted_at) >= DUTY_DEADLINE;
        let all = self
            .all_written_at
            .is_none_or(|at| now.saturating_duration_since(at) >= DUTY_RESEND);
        let target = |channel: &Channel| {
            let id = channel.info.id();
            let posted = self.posted.iter().find(|d| d.channel() == id);
            match posted {
                Some(duty) if !expired && channel.still < STALL_READINGS => *duty,
                _ => Duty::full(id),
            }
        };
        self.pending = self
            .channels
            .iter()
            .map(|c| (c, target(c)))
            .filter(|(c, duty)| all || c.written != *duty)
            .map(|(_, duty)| duty)
            .collect();
        (!self.pending.is_empty()).then(|| self.pending.clone())
    }

    /// The last duties reached the device. Ends a row of failures.
    pub fn written(&mut self, now: Instant) {
        self.failures = 0;
        if self.pending.len() == self.channels.len() {
            self.all_written_at = Some(now);
        }
        for duty in self.pending.drain(..) {
            let channel = self
                .channels
                .iter_mut()
                .find(|c| c.info.id() == duty.channel());
            if let Some(channel) = channel {
                channel.written = duty;
            }
        }
    }

    /// [`Recovery::Restart`] worked, so the device is at 100 percent again. Failures still count
    /// until the next [`Self::written`], so a device cannot restart forever.
    pub fn restarted(&mut self, now: Instant) {
        self.pending.clear();
        self.all_written_at = Some(now);
        for channel in &mut self.channels {
            channel.written = Duty::full(channel.info.id());
        }
    }

    /// The last write or restart failed, or the speeds could not be read.
    pub fn failed(&mut self) -> Recovery {
        self.pending.clear();
        self.all_written_at = None;
        self.failures = self.failures.saturating_add(1);
        match self.failures {
            GIVE_UP_AFTER.. => Recovery::GiveUp,
            RESTART_AFTER => Recovery::Restart,
            _ => Recovery::Retry,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_channels;
    use glint_core::types::CONTROL_PERIOD;
    use proptest::prelude::*;
    use std::time::Duration;

    /// Duties for the channels 0, 1 and 2.
    fn duties(percents: [u8; 3]) -> Vec<Duty> {
        let channels = test_channels();
        let pairs = channels.iter().zip(percents);
        pairs.map(|(c, p)| c.duty(f64::from(p))).collect()
    }

    fn speeds(rpm: [u16; 3]) -> Vec<Rpm> {
        let pairs = (0u8..).zip(rpm);
        pairs.map(|(channel, rpm)| Rpm { channel, rpm }).collect()
    }

    /// A keeper whose device runs at `percents`.
    fn running(now: Instant, percents: [u8; 3]) -> Keeper {
        let mut keeper = Keeper::new(&test_channels(), now);
        keeper.post(now, duties(percents));
        keeper.due(now).unwrap();
        keeper.written(now);
        keeper
    }

    #[test]
    fn only_changes_are_written() {
        let now = Instant::now();
        let mut keeper = Keeper::new(&test_channels(), now);
        assert_eq!(keeper.due(now), None, "init wrote 100 percent");
        keeper.post(now, duties([60, 100, 40]));
        let changed = vec![duties([60, 100, 40])[0], duties([60, 100, 40])[2]];
        assert_eq!(keeper.due(now), Some(changed.clone()));
        assert_eq!(keeper.due(now), Some(changed), "not written yet");
        keeper.written(now);
        assert_eq!(keeper.due(now), None);
        keeper.post(now, vec![]);
        assert_eq!(keeper.due(now).unwrap().len(), 2, "no duty is full speed");
    }

    #[test]
    fn unchanged_duties_are_sent_again() {
        let start = Instant::now();
        let mut keeper = running(start, [60, 30, 40]);
        let almost = start + DUTY_RESEND - Duration::from_millis(1);
        keeper.post(almost, duties([60, 35, 40]));
        assert_eq!(keeper.due(almost).unwrap().len(), 1);
        keeper.written(almost);
        // A single change does not delay the others.
        let now = start + DUTY_RESEND;
        assert_eq!(keeper.due(now), Some(duties([60, 35, 40])));
        keeper.written(now);
        assert_eq!(keeper.due(now), None);
    }

    #[test]
    fn a_silent_controller_gives_full_speed_until_it_is_back() {
        let start = Instant::now();
        let mut keeper = running(start, [60, 30, 40]);
        let almost = start + DUTY_DEADLINE - Duration::from_millis(1);
        assert_eq!(keeper.due(almost), None);
        let late = start + DUTY_DEADLINE;
        assert_eq!(keeper.due(late), Some(duties([100; 3])));
        keeper.written(late);
        assert_eq!(keeper.due(late), None);
        keeper.post(late, duties([60, 30, 40]));
        assert_eq!(keeper.due(late), Some(duties([60, 30, 40])));
    }

    #[test]
    fn a_stalled_pump_is_reported_once_and_held_at_full_speed() {
        let pump = [Stalled {
            channel: 0,
            name: "channel 0".into(),
        }];
        for still in [speeds([0, 0, 0]), speeds([0, 900, 900]), vec![]] {
            let now = Instant::now();
            let mut keeper = running(now, [60, 30, 40]);
            for _ in 1..STALL_READINGS {
                assert_eq!(keeper.observe(&still), []);
            }
            assert_eq!(keeper.due(now), None);
            assert_eq!(keeper.observe(&still), pump, "only the pump");
            assert_eq!(keeper.due(now), Some(vec![Duty::full(0)]));
            keeper.written(now);
            for _ in 0..10 {
                assert_eq!(keeper.observe(&still), [], "reported once");
                keeper.post(now, duties([60, 30, 40]));
                assert_eq!(keeper.due(now), None, "held");
            }
            assert_eq!(keeper.observe(&speeds([900, 0, 0])), []);
            assert_eq!(keeper.due(now), Some(vec![duties([60, 30, 40])[0]]));
            keeper.written(now);
            let again: Vec<_> = (0..STALL_READINGS)
                .flat_map(|_| keeper.observe(&still))
                .collect();
            assert_eq!(again, pump);
        }
    }

    #[test]
    fn a_turn_in_between_is_no_stall() {
        let mut keeper = running(Instant::now(), [60, 30, 40]);
        for reading in 0..20 {
            let rpm = if reading % STALL_READINGS == 4 {
                800
            } else {
                0
            };
            assert_eq!(keeper.observe(&speeds([rpm, 0, 0])), []);
        }
    }

    #[test]
    fn failed_writes_retry_restart_and_give_up() {
        let now = Instant::now();
        let mut keeper = running(now, [60, 30, 40]);
        let mut fail = |restart_works: bool| {
            let mut steps = Vec::new();
            for _ in 0..GIVE_UP_AFTER {
                steps.push(keeper.failed());
                if steps.last() == Some(&Recovery::Restart) && restart_works {
                    keeper.restarted(now);
                }
                assert!(keeper.due(now).is_some(), "something to try again");
            }
            keeper.written(now);
            steps
        };
        use Recovery::{GiveUp, Restart, Retry};
        let expected = [Retry, Retry, Restart, Retry, Retry, GiveUp];
        assert_eq!(fail(false), expected);
        assert_eq!(fail(true), expected, "a good write starts a new count");
    }

    #[test]
    fn after_a_failure_everything_is_written_again() {
        let now = Instant::now();
        let mut keeper = running(now, [60, 30, 40]);
        keeper.post(now, duties([60, 50, 40]));
        keeper.due(now).unwrap();
        keeper.failed();
        // The failed write may have arrived, so going back is a change too.
        keeper.post(now, duties([60, 30, 40]));
        assert_eq!(keeper.due(now), Some(duties([60, 30, 40])));
    }

    #[test]
    fn a_restart_leaves_full_speed() {
        let now = Instant::now();
        let mut keeper = running(now, [60, 100, 40]);
        keeper.failed();
        keeper.restarted(now);
        let posted = duties([60, 100, 40]);
        assert_eq!(keeper.due(now), Some(vec![posted[0], posted[2]]));
    }

    #[derive(Debug, Clone)]
    struct Period {
        post: Option<[u8; 3]>,
        pump_turns: bool,
        write_works: bool,
        /// A write that failed can still have reached the device.
        arrives: bool,
    }

    fn any_period() -> impl Strategy<Value = Period> {
        let percents = prop::array::uniform3(0u8..=100);
        let post = prop::option::weighted(0.6, percents);
        let rest = (
            prop::bool::weighted(0.4),
            prop::bool::weighted(0.8),
            any::<bool>(),
        );
        (post, rest).prop_map(|(post, (pump_turns, write_works, arrives))| Period {
            post,
            pump_turns,
            write_works,
            arrives,
        })
    }

    #[test]
    fn new_channels_start_at_full_speed_and_known_ones_stay() {
        let now = Instant::now();
        let all = test_channels();
        let mut keeper = Keeper::new(&all[..2], now);
        for _ in 0..STALL_READINGS {
            keeper.observe(&[]);
        }
        keeper.post(now, duties([60, 40, 40]));
        keeper.due(now);
        keeper.written(now);
        keeper.set_channels(&all[1..], now);
        assert!(!keeper.stalled(0), "gone");
        let due: Vec<_> = keeper.due(now).unwrap();
        assert_eq!(due, duties([60, 40, 40])[2..], "only the new one");
        keeper.set_channels(&all[..2], now);
        assert!(keeper.due(now).unwrap().iter().all(|d| d.channel() == 0));
    }

    proptest! {
        /// After every period without a failed write, the device runs at what it should.
        #[test]
        fn the_device_follows(periods in prop::collection::vec(any_period(), 1..60)) {
            let start = Instant::now();
            let mut keeper = Keeper::new(&test_channels(), start);
            let mut device = duties([100; 3]);
            let (mut posted, mut posted_at, mut still) = (duties([100; 3]), start, 0);
            for (n, period) in (1u32..).zip(periods) {
                let now = start + CONTROL_PERIOD * n;
                if let Some(percents) = period.post {
                    (posted, posted_at) = (duties(percents), now);
                    keeper.post(now, posted.clone());
                }
                still = if period.pump_turns { 0 } else { still + 1 };
                let rpm = u16::from(period.pump_turns) * 2000;
                let reported = keeper.observe(&speeds([rpm, 0, 0]));
                prop_assert_eq!(reported.len(), usize::from(still == STALL_READINGS));

                let due = keeper.due(now);
                if period.write_works || period.arrives {
                    for duty in due.iter().flatten() {
                        device[usize::from(duty.channel())] = *duty;
                    }
                }
                if due.is_some() && !period.write_works {
                    keeper.failed();
                    continue;
                }
                if due.is_some() {
                    keeper.written(now);
                }
                let mut expected = posted.clone();
                if now - posted_at >= DUTY_DEADLINE {
                    expected = duties([100; 3]);
                }
                if still >= STALL_READINGS {
                    expected[0] = Duty::full(0);
                }
                prop_assert_eq!(&device, &expected);
            }
        }
    }
}
