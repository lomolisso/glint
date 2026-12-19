//! Records the traffic of a device while glint runs, in the format of [`crate::recording`].

use std::io::Write;
use std::time::{Duration, Instant};

use super::{HidIo, I2cIo, Io, Result};
use crate::recording::{Kind, Transfer};

/// Wraps a transport so that every transfer is also written to `out`, with `serial` masked.
/// Everything lands in one operation named `session`. Failed calls become comments.
pub fn record(io: Io, serial: &str, out: Box<dyn Write + Send>) -> Io {
    let mut log = Log {
        out: Some(out),
        serial: serial.into(),
        start: Instant::now(),
    };
    log.line("@ session | recorded by glint");
    match io {
        Io::Hid(io) => Io::Hid(Box::new(Recorder { io, log })),
        Io::I2c(io) => Io::I2c(Box::new(Recorder { io, log })),
    }
}

struct Log {
    /// `None` after a failed write. A full disk must not stop the device.
    out: Option<Box<dyn Write + Send>>,
    serial: String,
    start: Instant,
}

impl Log {
    fn line(&mut self, line: &str) {
        let Some(out) = &mut self.out else { return };
        if let Err(e) = out.write_all(format!("{line}\n").as_bytes()) {
            tracing::warn!("recording stopped: {e}");
            self.out = None;
        }
    }

    fn add<T>(&mut self, kind: Kind, data: &[u8], result: &Result<T>) {
        let time = self.start.elapsed().as_secs_f64();
        let mut transfer = Transfer::new(kind, data);
        transfer.mask(&self.serial);
        self.line(&match result {
            Ok(_) => format!("{time:.6} {transfer}"),
            Err(e) => format!("# {time:.6} {transfer}: {e}"),
        });
    }
}

struct Recorder<T: ?Sized> {
    log: Log,
    io: Box<T>,
}

impl HidIo for Recorder<dyn HidIo> {
    fn write(&mut self, report: &[u8]) -> Result<()> {
        let result = self.io.write(report);
        self.log.add(Kind::Out, report, &result);
        result
    }

    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize> {
        let result = self.io.read(buf, timeout);
        let length = result.clone().unwrap_or(0);
        let data = buf.get(..length).unwrap_or_default();
        self.log.add(Kind::In, data, &result);
        result
    }

    fn set_feature(&mut self, report: &[u8]) -> Result<()> {
        let result = self.io.set_feature(report);
        self.log.add(Kind::SetFeature, report, &result);
        result
    }

    fn get_feature(&mut self, buf: &mut [u8]) -> Result<usize> {
        let result = self.io.get_feature(buf);
        // After a failure, the number of the report that was asked for.
        let length = result.clone().unwrap_or(1);
        let data = buf.get(..length).unwrap_or_default();
        self.log.add(Kind::GetFeature, data, &result);
        result
    }

    fn drain(&mut self) -> Result<()> {
        self.io.drain()
    }

    fn pause(&mut self, time: Duration) {
        self.io.pause(time);
    }
}

impl I2cIo for Recorder<dyn I2cIo> {
    fn read_byte(&mut self, register: u8) -> Result<u8> {
        let result = self.io.read_byte(register);
        let data: Vec<u8> = [register].into_iter().chain(result.clone().ok()).collect();
        self.log.add(Kind::ReadByte, &data, &result);
        result
    }

    fn write_byte(&mut self, register: u8, value: u8) -> Result<()> {
        let result = self.io.write_byte(register, value);
        self.log.add(Kind::WriteByte, &[register, value], &result);
        result
    }

    fn write_block(&mut self, register: u8, data: &[u8]) -> Result<()> {
        let result = self.io.write_block(register, data);
        let data = [&[register], data].concat();
        self.log.add(Kind::WriteBlock, &data, &result);
        result
    }

    fn write(&mut self, data: &[u8]) -> Result<()> {
        let result = self.io.write(data);
        self.log.add(Kind::RawWrite, data, &result);
        result
    }

    fn read(&mut self, buf: &mut [u8]) -> Result<()> {
        let result = self.io.read(buf);
        let data = if result.is_ok() { &*buf } else { &[] };
        self.log.add(Kind::RawRead, data, &result);
        result
    }

    fn pause(&mut self, time: Duration) {
        self.io.pause(time);
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io;

    use super::*;
    use crate::error::TransportError;
    use crate::recording::Recording;
    use crate::testing::Fake;

    const SERIAL: &str = "AB12CD34";
    const WAIT: Duration = Duration::from_millis(1);

    /// Records what `work` does and returns the text of the file.
    fn recorded(io: Io, work: impl FnOnce(&mut Io)) -> String {
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut io = record(io, SERIAL, Box::new(file.reopen().unwrap()));
        work(&mut io);
        fs::read_to_string(file.path()).unwrap()
    }

    fn masked(fake: &Fake) -> Vec<Transfer> {
        let mut log = fake.log();
        log.iter_mut().for_each(|t| t.mask(SERIAL));
        log
    }

    fn parsed(text: &str) -> Vec<Transfer> {
        let recording: Recording = text.parse().unwrap();
        assert_eq!(recording.operations.len(), 1);
        recording.operations[0].transfers().cloned().collect()
    }

    #[test]
    fn a_hid_recording_equals_the_log_without_the_serial() {
        let fake = Fake::model(|_| Some([&[5], SERIAL.as_bytes(), &[0, 0]].concat())).fail_at(4);
        let text = recorded(Io::Hid(Box::new(fake.clone())), |io| {
            let Io::Hid(io) = io else { panic!() };
            let mut buf = [0x52; 64];
            io.write(&[0, 8, 1, 0]).unwrap();
            assert_eq!(io.read(&mut buf, WAIT), Ok(11));
            assert_eq!(&buf[1..9], SERIAL.as_bytes(), "the driver sees the serial");
            buf[0] = 0x52;
            assert_eq!(io.get_feature(&mut buf), Ok(12));
            io.set_feature(&[3, 1]).unwrap();
            assert_eq!(io.read(&mut buf, WAIT), Err(TransportError::Timeout));
            io.write(&[0, 9]).unwrap();
            io.drain().unwrap();
            assert_eq!(io.read(&mut buf, WAIT), Err(TransportError::Timeout));
            io.pause(WAIT);
        });
        assert_eq!(fake.log().len(), 5);
        assert_eq!(parsed(&text), masked(&fake));
        assert!(!text.contains("41 42 31 32"), "{text}");
        assert!(text.contains(" in 0: no answer in time"), "{text}");
        assert_eq!(fake.pauses(), [WAIT], "a pause reaches the transport");
    }

    #[test]
    fn an_i2c_recording_equals_the_log() {
        let fake = Fake::model(|_| Some(vec![0xab, 0x12, 0xcd, 0x34]));
        let text = recorded(Io::I2c(Box::new(fake.clone())), |io| {
            let Io::I2c(io) = io else { panic!() };
            assert_eq!(io.read_byte(0x43), Ok(0xab));
            io.write_byte(0x21, 0).unwrap();
            io.write_block(0x31, &[1, 2, 0]).unwrap();
            io.write(&[0xab, 0]).unwrap();
            let mut buf = [0; 4];
            io.read(&mut buf).unwrap();
            assert_eq!(buf, [0xab, 0x12, 0xcd, 0x34]);
        });
        let kinds = parsed(&text).iter().map(|t| t.kind).collect::<Vec<_>>();
        use Kind::*;
        assert_eq!(
            kinds,
            [ReadByte, WriteByte, WriteBlock, RawWrite, RawRead],
            "{text}"
        );
        // The fake logs its whole answer, the recorder the one byte that was read.
        assert_eq!(parsed(&text)[1..], masked(&fake)[1..]);
        assert_eq!(parsed(&text)[0].data, [0x43, 0xab]);
    }

    #[test]
    fn a_failing_file_does_not_stop_the_device() {
        struct Full;
        impl Write for Full {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::StorageFull.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let fake = Fake::model(|_| None);
        let io = record(Io::Hid(Box::new(fake.clone())), SERIAL, Box::new(Full));
        let Io::Hid(mut io) = io else { panic!() };
        io.write(&[1]).unwrap();
        assert_eq!(fake.log().len(), 1);
    }
}
