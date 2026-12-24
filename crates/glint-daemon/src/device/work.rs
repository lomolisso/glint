//! What a device does while it runs, one transaction at a time.

use std::time::{Duration, Instant};

use glint_core::DeviceError;
use glint_core::device::{Progress, Screen, Upload};
use glint_core::types::CONTROL_PERIOD;
use glint_effects::canvas::Canvas;

use super::Unit;

/// A device with cooling goes on without lights after this many failed frames in a row.
const LIGHT_ATTEMPTS: u32 = 3;
const LIGHT_RETRY: Duration = Duration::from_secs(1);

impl Unit {
    /// Restarts the device after a failure, or writes the speeds that are due.
    pub(super) fn cool(&mut self, now: Instant) -> bool {
        let Some(live) = self.live.as_ref().filter(|live| live.paused_until <= now) else {
            return false;
        };
        if live.restart {
            self.try_restart(now);
            return true;
        }
        self.write_duties(now)
    }

    /// Does one of the other things, the most urgent one first. `false` if there is nothing to do.
    pub(super) fn work(&mut self, now: Instant) -> bool {
        let Some(live) = &self.live else {
            let due = self.start_at.is_some_and(|at| at <= now);
            if due {
                self.start(now);
            }
            return due;
        };
        if now < live.paused_until {
            return false;
        }
        if (live.cools || live.has_sensors) && live.speeds_at <= now {
            self.read_speeds(now);
            return true;
        }
        if live.temperatures_due {
            self.read_temperatures(now);
            return true;
        }
        self.keep_alive(now)
            || self.show_picture(now)
            || self.store_part(now)
            || self.show_stats(now)
            || self.show_frame(now)
    }

    /// When there is something to do again without new mail.
    pub(super) fn next(&self, now: Instant) -> Option<Instant> {
        let Some(live) = &self.live else {
            return self.start_at;
        };
        if now < live.paused_until {
            return Some(live.paused_until);
        }
        let speeds = (live.cools || live.has_sensors).then_some(live.speeds_at);
        let frame = live.frame.as_ref().map(|_| live.frame_at);
        speeds.into_iter().chain(frame).chain(live.upload_at).min()
    }

    fn write_duties(&mut self, now: Instant) -> bool {
        let Some(live) = &mut self.live else {
            return false;
        };
        let Some(duties) = live.keeper.due(now) else {
            return false;
        };
        match live.session.set_duties(&duties) {
            Ok(()) => {
                live.keeper.written(now);
                live.active_at = now;
                let ids: Vec<_> = live.session.channels().iter().map(|c| c.id()).collect();
                self.publish(|device| {
                    for (id, channel) in ids.iter().zip(&mut device.channels) {
                        let duty = duties.iter().find(|d| d.channel() == *id);
                        channel.percent = duty.map(|d| d.percent()).or(channel.percent);
                    }
                });
            }
            Err(error) => self.failed(now, &error),
        }
        true
    }

    /// Speeds that cannot be read count as a pump that does not turn.
    fn read_speeds(&mut self, now: Instant) {
        let Some(live) = &mut self.live else {
            return;
        };
        live.speeds_at = now + CONTROL_PERIOD;
        live.temperatures_due = live.has_sensors;
        if !live.cools {
            return;
        }
        let found = live.session.find_channels();
        if found == Ok(true) {
            self.channels_found(now);
        }
        let Some(live) = &mut self.live else {
            return;
        };
        let result = found.and_then(|_| live.session.speeds());
        let speeds = result.as_deref().unwrap_or_default();
        for pump in live.keeper.observe(speeds) {
            tracing::error!("`{}` does not turn, held at 100 percent", pump.name);
        }
        let channels = live.session.channels().iter().map(|channel| {
            let speed = speeds.iter().find(|s| s.channel == channel.id());
            (speed.map(|s| s.rpm), live.keeper.stalled(channel.id()))
        });
        let channels: Vec<_> = channels.collect();
        self.publish(|device| {
            for ((rpm, stalled), channel) in channels.into_iter().zip(&mut device.channels) {
                (channel.rpm, channel.stalled) = (rpm, stalled);
            }
        });
        match result {
            Ok(_) => self.active(now),
            Err(error) => self.failed(now, &error),
        }
    }

    /// Curves that use a failed sensor go to full speed, see [`glint_cooling::controller`].
    fn read_temperatures(&mut self, now: Instant) {
        let Some(live) = &mut self.live else {
            return;
        };
        live.temperatures_due = false;
        let result = match live.session.sensors() {
            Ok(Some(sensors)) => sensors.temperatures(),
            Ok(None) => return,
            Err(error) => Err(error),
        };
        self.shared.board.update(&self.member.name, |status| {
            let shown = status.device.sensors.iter_mut();
            for (reading, shown) in status.readings.iter_mut().zip(shown) {
                reading.at = now;
                reading.value = match &result {
                    Err(error) => Err(error.to_string()),
                    Ok(readings) => readings
                        .iter()
                        .find(|r| r.sensor == reading.info.id)
                        .ok_or("no reading".to_string())
                        .and_then(|r| r.value.map_err(|e| e.to_string())),
                };
                shown.celsius = reading.value.as_ref().ok().map(|c| c.get());
            }
        });
        match result {
            Ok(_) => self.active(now),
            Err(error) if self.is_lost(&error) => self.lose(now),
            Err(error) => tracing::warn!("temperatures not read: {error}"),
        }
    }

    fn keep_alive(&mut self, now: Instant) -> bool {
        let Some(live) = &mut self.live else {
            return false;
        };
        let silent = now.saturating_duration_since(live.active_at);
        if live
            .session
            .keepalive_every()
            .is_none_or(|every| silent < every)
        {
            return false;
        }
        match live.session.keepalive() {
            Ok(()) => live.active_at = now,
            Err(error) => self.failed(now, &error),
        }
        true
    }

    fn show_picture(&mut self, now: Instant) -> bool {
        let (Some(live), Some(picture)) = (&mut self.live, self.picture.take()) else {
            return false;
        };
        let result = match live.session.screen() {
            Ok(None) => return false,
            Err(error) => Err(error),
            Ok(Some(screen)) => match picture {
                None => {
                    live.settings = None;
                    screen.hide()
                }
                Some(picture) if live.settings != Some(picture.settings) => {
                    let result = screen.configure(picture.settings);
                    if result.is_ok() {
                        live.settings = Some(picture.settings);
                        self.picture = Some(Some(picture));
                    }
                    result
                }
                Some(picture) => show(screen, &picture.canvas),
            },
        };
        match result {
            // The picture is at fault, not the device.
            Err(DeviceError::Invalid(error)) => self.note(&format!("picture not shown: {error}")),
            Err(error) => self.failed(now, &error),
            Ok(()) => self.worked(now),
        }
        true
    }

    pub(super) fn store(&mut self, now: Instant, upload: Upload) {
        let Some(live) = &mut self.live else {
            return self.publish(|d| d.storing = None);
        };
        let started = match live.session.panel() {
            Ok(Some(panel)) => panel.start_upload(upload),
            Ok(None) => return self.publish(|d| d.storing = None),
            Err(error) => Err(error),
        };
        match started {
            Ok(()) => {
                tracing::info!("storing a picture");
                // What the look wants is set again afterwards.
                live.panel = None;
                live.upload_at = Some(now);
            }
            Err(error) => {
                self.publish(|d| d.storing = None);
                self.note(&format!("picture not stored: {error}"));
            }
        }
    }

    /// Sends the next part of the picture, if it is due.
    fn store_part(&mut self, now: Instant) -> bool {
        let Some(live) = &mut self.live else {
            return false;
        };
        if live.upload_at.is_none_or(|at| now < at) {
            return false;
        }
        let progress = match live.session.panel() {
            Ok(Some(panel)) => panel.upload_step(),
            Ok(None) => Ok(Progress::Done),
            Err(error) => Err(error),
        };
        live.upload_at = None;
        match progress {
            Ok(Progress::Busy { percent, wait }) => {
                // The time of the transfer does not count.
                let spent = now.max(Instant::now());
                live.upload_at = Some(spent + wait);
                self.worked(now);
                self.publish(|d| d.storing = Some(percent));
            }
            Ok(Progress::Done) => {
                tracing::info!("the picture is stored");
                self.worked(now);
                self.publish(|d| d.storing = None);
            }
            Err(error) => {
                tracing::error!("the picture is incomplete, store it again after a restart");
                self.failed(now, &error);
            }
        }
        true
    }

    fn show_stats(&mut self, now: Instant) -> bool {
        let Some(live) = &mut self.live else {
            return false;
        };
        if live.upload_at.is_some() {
            return false;
        }
        let Some((settings, stats)) = live.stats.take() else {
            return false;
        };
        let new = live.panel != Some(settings);
        let result = match live.session.panel() {
            Ok(None) => return false,
            Err(error) => Err(error),
            Ok(Some(panel)) if new => {
                let result = panel.configure(&settings);
                if result.is_ok() {
                    live.panel = Some(settings);
                    live.stats = Some((settings, stats));
                }
                result
            }
            // Nobody would see the values.
            Ok(Some(_)) if !settings.on || settings.shown == [false; 8] => return false,
            Ok(Some(panel)) => panel.show_stats(&stats),
        };
        match result {
            // The values are at fault, not the device.
            Err(DeviceError::Invalid(error)) => self.note(&format!("values not shown: {error}")),
            Err(error) => self.failed(now, &error),
            Ok(()) => self.worked(now),
        }
        true
    }

    fn show_frame(&mut self, now: Instant) -> bool {
        let frame_gap = self.member.entry.driver.frame_gap();
        let Some(live) = &mut self.live else {
            return false;
        };
        if now < live.frame_at {
            return false;
        }
        let Some(frame) = live.frame.take().filter(|f| f.len() == live.leds) else {
            return false;
        };
        if live.light_failures >= LIGHT_ATTEMPTS {
            return false;
        }
        live.frame_at = now + frame_gap;
        let result = match live.session.lighting() {
            Ok(None) => return false,
            Ok(Some(lighting)) => lighting.set_leds(&frame),
            Err(error) => Err(error),
        };
        match result {
            Ok(()) => {
                live.light_failures = 0;
                self.worked(now);
            }
            Err(error) if live.cools && !self.is_lost(&error) => self.light_failed(now, &error),
            Err(error) => self.failed(now, &error),
        }
        true
    }

    /// Something was sent, or an answer came.
    fn active(&mut self, now: Instant) {
        if let Some(live) = &mut self.live {
            live.active_at = now;
        }
    }

    /// Something other than speeds worked. Only a speed ends the count of failures of a device with
    /// cooling.
    fn worked(&mut self, now: Instant) {
        self.active(now);
        if let Some(live) = self.live.as_mut().filter(|live| !live.cools) {
            live.keeper.written(now);
        }
    }

    /// Lights are not worth a restart of the pump. If the whole device has a problem, the next
    /// speed shows it.
    fn light_failed(&mut self, now: Instant, error: &DeviceError) {
        let Some(live) = &mut self.live else {
            return;
        };
        live.light_failures += 1;
        live.frame_at = now + LIGHT_RETRY;
        if live.light_failures == LIGHT_ATTEMPTS {
            self.note(&format!("lights are off until the next start: {error}"));
        } else {
            tracing::warn!("lights not written: {error}");
        }
    }

    /// A problem that does not stop the device. Logged once.
    fn note(&self, problem: &str) {
        let mut new = false;
        self.publish(|device| {
            new = device.error.as_deref() != Some(problem);
            device.error = Some(problem.into());
        });
        if new {
            tracing::warn!("{problem}");
        }
    }
}

/// Draws only what the driver has not kept.
fn show(screen: &mut dyn Screen, canvas: &Canvas) -> Result<(), DeviceError> {
    if let Some(key) = canvas.key
        && screen.show_again(key)?
    {
        return Ok(());
    }
    screen.show(&canvas.draw(), canvas.key)
}
