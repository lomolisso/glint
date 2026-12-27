use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use crate::error::TransportError;
use crate::recording::{Kind, Operation, Transfer};
use crate::transport::{HidIo, I2cIo};

type Result<T> = std::result::Result<T, TransportError>;
/// Answers a request. For `Out` the answer is queued as an input report. For reads the request
/// holds only the register or report number, and the answer is what is read. `None` is no answer.
type Model = Box<dyn FnMut(&Transfer) -> Option<Vec<u8>> + Send>;

enum Source {
    Recording(VecDeque<Transfer>),
    Model(Model),
}

struct State {
    source: Source,
    log: Vec<Transfer>,
    replies: VecDeque<Vec<u8>>,
    pauses: Vec<Duration>,
    calls: usize,
    fail_at: Option<usize>,
    fail_from: Option<usize>,
    unplugged: bool,
}

/// A device without hardware, for both buses. Clones share their state, so a test can keep one
/// and look at the traffic while a driver owns the other.
#[derive(Clone)]
pub struct Fake(Arc<Mutex<State>>);

impl Fake {
    fn with(source: Source) -> Self {
        Self(Arc::new(Mutex::new(State {
            source,
            log: Vec::new(),
            replies: VecDeque::new(),
            pauses: Vec::new(),
            calls: 0,
            fail_at: None,
            fail_from: None,
            unplugged: false,
        })))
    }

    /// Plays one recorded operation. Any write that differs from the recording panics.
    /// Call [`Fake::finish`] at the end.
    pub fn replay(operation: &Operation) -> Self {
        Self::with(Source::Recording(operation.transfers().cloned().collect()))
    }

    /// A device that answers requests in any order.
    pub fn model(model: impl FnMut(&Transfer) -> Option<Vec<u8>> + Send + 'static) -> Self {
        Self::with(Source::Model(Box::new(model)))
    }

    /// Makes call number `n`, counted from 0, fail with a timeout.
    pub fn fail_at(self, n: usize) -> Self {
        self.state().fail_at = Some(n);
        self
    }

    /// Makes call number `n` and every later one fail with a timeout.
    pub fn fail_from(self, n: usize) -> Self {
        self.state().fail_from = Some(n);
        self
    }

    /// Every later call fails with `Gone`.
    pub fn unplug(&self) {
        self.state().unplugged = true;
    }

    /// All transfers so far that did not fail.
    pub fn log(&self) -> Vec<Transfer> {
        self.state().log.clone()
    }

    /// How many calls were made, failed ones included.
    pub fn calls(&self) -> usize {
        self.state().calls
    }

    pub fn pauses(&self) -> Vec<Duration> {
        self.state().pauses.clone()
    }

    /// Panics if the recording was not played to the end.
    pub fn finish(&self) {
        if let Source::Recording(left) = &self.state().source
            && let Some(next) = left.front()
        {
            panic!(
                "{} recorded transfers are missing, next: {next}",
                left.len()
            );
        }
    }

    /// Asks the model directly, for a fake that alters the answers of another one.
    pub(super) fn ask(&self, request: &Transfer) -> Option<Vec<u8>> {
        match &mut self.state().source {
            Source::Model(model) => model(request),
            Source::Recording(_) => None,
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Runs one call. `sent` is the number of leading bytes that the caller provides.
    fn call(&self, kind: Kind, data: &[u8]) -> Result<Vec<u8>> {
        let mut state = self.state();
        let call = state.calls;
        state.calls += 1;
        if state.unplugged {
            return Err(TransportError::Gone);
        }
        if state.fail_at == Some(call) || state.fail_from.is_some_and(|n| call >= n) {
            return Err(TransportError::Timeout);
        }
        let request = Transfer::new(kind, data);
        let reads = matches!(
            kind,
            Kind::In | Kind::GetFeature | Kind::ReadByte | Kind::RawRead
        );
        let state = &mut *state;
        let (answer, logged) = match &mut state.source {
            Source::Recording(left) => {
                let expected = left.pop_front();
                let same = expected.as_ref().is_some_and(|e| {
                    e.kind == kind
                        && if reads {
                            e.data.starts_with(data)
                        } else {
                            e.data == data
                        }
                });
                if !same && !std::thread::panicking() {
                    let expected = expected.map_or("the end".into(), |e| e.to_string());
                    panic!("recording differs\nexpected: {expected}\n     got: {request}");
                }
                let transfer = expected.unwrap_or(request);
                let answer = transfer.data.get(data.len()..).unwrap_or_default().to_vec();
                (answer, transfer)
            }
            Source::Model(_) if kind == Kind::In => {
                let reply = state.replies.pop_front().ok_or(TransportError::Timeout)?;
                (reply.clone(), Transfer::new(kind, reply))
            }
            Source::Model(model) => {
                let answer = model(&request);
                if reads {
                    let answer = answer.ok_or(TransportError::Io(6))?;
                    let logged = Transfer::new(kind, [data, &answer].concat());
                    (answer, logged)
                } else {
                    state.replies.extend(answer);
                    (Vec::new(), request)
                }
            }
        };
        state.log.push(logged);
        Ok(answer)
    }
}

/// Copies as much as fits and returns the number of bytes.
fn fill(buf: &mut [u8], data: &[u8]) -> usize {
    let n = buf.len().min(data.len());
    buf[..n].copy_from_slice(&data[..n]);
    n
}

impl HidIo for Fake {
    fn write(&mut self, report: &[u8]) -> Result<()> {
        self.call(Kind::Out, report).map(drop)
    }

    fn read(&mut self, buf: &mut [u8], _timeout: Duration) -> Result<usize> {
        Ok(fill(buf, &self.call(Kind::In, &[])?))
    }

    fn set_feature(&mut self, report: &[u8]) -> Result<()> {
        self.call(Kind::SetFeature, report).map(drop)
    }

    fn get_feature(&mut self, buf: &mut [u8]) -> Result<usize> {
        let answer = self.call(Kind::GetFeature, &buf[..1])?;
        Ok(1 + fill(&mut buf[1..], &answer))
    }

    fn drain(&mut self) -> Result<()> {
        let mut state = self.state();
        if state.unplugged {
            state.calls += 1;
            return Err(TransportError::Gone);
        }
        state.replies.clear();
        Ok(())
    }

    fn pause(&mut self, time: Duration) {
        self.state().pauses.push(time);
    }
}

impl I2cIo for Fake {
    fn read_byte(&mut self, register: u8) -> Result<u8> {
        let answer = self.call(Kind::ReadByte, &[register])?;
        answer.first().copied().ok_or(TransportError::Timeout)
    }

    fn write_byte(&mut self, register: u8, value: u8) -> Result<()> {
        self.call(Kind::WriteByte, &[register, value]).map(drop)
    }

    fn write_block(&mut self, register: u8, data: &[u8]) -> Result<()> {
        assert!(data.len() <= 32, "an SMBus block holds at most 32 bytes");
        self.call(Kind::WriteBlock, &[&[register], data].concat())
            .map(drop)
    }

    fn write(&mut self, data: &[u8]) -> Result<()> {
        self.call(Kind::RawWrite, data).map(drop)
    }

    fn read(&mut self, buf: &mut [u8]) -> Result<()> {
        let answer = self.call(Kind::RawRead, &[])?;
        if fill(buf, &answer) < buf.len() {
            return Err(TransportError::Timeout);
        }
        Ok(())
    }

    fn pause(&mut self, time: Duration) {
        self.state().pauses.push(time);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording::Recording;

    const WAIT: Duration = Duration::from_millis(1);

    fn operation() -> Operation {
        let text =
            "@ x\n0 out 4 00 08 01\n0 in 4 00 01\n0 get-feature 3 52 01 02\n0 read-byte 2 43 1b\n";
        text.parse::<Recording>().unwrap().operations.remove(0)
    }

    fn play(fake: &mut Fake) {
        let mut buf = [0; 8];
        HidIo::write(fake, &[0, 8, 1, 0]).unwrap();
        assert_eq!(HidIo::read(fake, &mut buf, WAIT), Ok(4));
        buf[0] = 0x52;
        assert_eq!(fake.get_feature(&mut buf), Ok(3));
        assert_eq!(buf[..3], [0x52, 1, 2]);
    }

    #[test]
    fn replay_accepts_the_same_traffic() {
        let mut fake = Fake::replay(&operation());
        play(&mut fake);
        assert_eq!(fake.read_byte(0x43), Ok(0x1b));
        fake.finish();
    }

    #[test]
    #[should_panic(expected = "1 recorded transfers are missing, next: read-byte 2 43 1b")]
    fn replay_notices_missing_traffic() {
        let mut fake = Fake::replay(&operation());
        play(&mut fake);
        fake.finish();
    }

    #[test]
    #[should_panic(expected = "got: out 4 00 08 02")]
    fn replay_notices_a_wrong_byte() {
        let _ = HidIo::write(&mut Fake::replay(&operation()), &[0, 8, 2, 0]);
    }

    #[test]
    #[should_panic(expected = "expected: the end")]
    fn replay_notices_extra_traffic() {
        let mut fake = Fake::replay(&Operation::default());
        let _ = HidIo::write(&mut fake, &[0]);
    }

    #[test]
    fn a_model_answers_and_fails_on_demand() {
        let mut fake = Fake::model(|t| (t.kind == Kind::Out).then(|| vec![9])).fail_at(1);
        let mut buf = [0; 2];
        HidIo::write(&mut fake, &[1]).unwrap();
        assert_eq!(
            HidIo::read(&mut fake, &mut buf, WAIT),
            Err(TransportError::Timeout)
        );
        assert_eq!(HidIo::read(&mut fake, &mut buf, WAIT), Ok(1));
        assert_eq!(buf[0], 9);
        assert!(fake.read_byte(1).is_err(), "the model has no answer");
        assert_eq!((fake.calls(), fake.log().len()), (4, 2));
    }
}
