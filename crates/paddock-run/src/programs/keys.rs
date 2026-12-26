//! The keys of one line: written in a fixed order, and read by taking each expected key out, so that what is left over is unknown.

use super::{Answer, AnswerWord, Hundredths, MAX_LINE, READ, Reading, Refusal, Unread, V};
use serde_json::{Map, Value};

/// The most characters of a foreign word a message repeats.
const SHOWN: usize = 40;

/// A word from a line, short enough for a message.
pub(super) fn shown(word: &str) -> String {
    word.chars().take(SHOWN).collect()
}

/// The key that says why `key` is `null`.
fn why(key: &str) -> String {
    format!("{key}Why")
}

/// A line being written.
pub(super) struct Out(String);

impl Out {
    pub(super) fn new(event: &str, at: &str) -> Out {
        let mut o = Out(String::from("{"));
        o.text("@t", at);
        o.num("V", V);
        o.text("Event", event);
        o
    }

    fn put(&mut self, key: &str, value: &Value) {
        if self.0.len() > 1 {
            self.0.push(',');
        }
        self.0.push_str(&Value::from(key).to_string());
        self.0.push(':');
        self.0.push_str(&value.to_string());
    }

    fn put_reading(&mut self, key: &str, value: Reading<Value>) {
        match value {
            Ok(v) => self.put(key, &v),
            Err(w) => {
                self.put(key, &Value::Null);
                self.put(&why(key), &w.word().into());
            }
        }
    }

    pub(super) fn text(&mut self, key: &str, v: &str) {
        self.put(key, &v.into());
    }
    pub(super) fn opt_text(&mut self, key: &str, v: Option<&str>) {
        self.put(key, &v.into());
    }
    pub(super) fn num(&mut self, key: &str, v: u64) {
        self.put(key, &v.into());
    }
    pub(super) fn flag(&mut self, key: &str, v: bool) {
        self.put(key, &v.into());
    }
    pub(super) fn opt_int(&mut self, key: &str, v: Option<i64>) {
        self.put(key, &v.into());
    }
    pub(super) fn reading(&mut self, key: &str, v: Reading<u64>) {
        self.put_reading(key, v.map(Value::from));
    }
    pub(super) fn int_reading(&mut self, key: &str, v: Reading<i64>) {
        self.put_reading(key, v.map(Value::from));
    }
    pub(super) fn word_reading(&mut self, key: &str, v: Reading<&'static str>) {
        self.put_reading(key, v.map(Value::from));
    }
    pub(super) fn text_reading(&mut self, key: &str, v: Reading<&str>) {
        self.put_reading(key, v.map(Value::from));
    }
    pub(super) fn hundredths(&mut self, key: &str, v: Reading<Hundredths>) {
        self.put_reading(key, v.map(|h| Value::from(f64::from(h.0) / 100.0)));
    }

    pub(super) fn done(mut self) -> String {
        self.0.push('}');
        self.0
    }
}

/// The keys of a line being read.
pub(super) struct Keys(Map<String, Value>, u64);

impl Keys {
    /// The object of a line, its version checked before anything else is looked at.
    pub(super) fn open(bytes: &[u8]) -> Result<Keys, Refusal> {
        if bytes.len() > MAX_LINE {
            return Err(Refusal::TooLong(bytes.len()));
        }
        // conformance: dropped-error — text that is no JSON is no object either, and the refusal says that
        let Ok(Value::Object(map)) = serde_json::from_slice(bytes) else {
            return Err(Refusal::NotAnObject);
        };
        let mut k = Keys(map, V);
        k.1 = k.num("V")?;
        if READ.contains(&k.1) {
            Ok(k)
        } else {
            Err(Refusal::Version(k.1))
        }
    }

    /// The version the line was written in.
    pub(super) fn version(&self) -> u64 {
        self.1
    }

    /// Refuses what no reader took.
    pub(super) fn close(self) -> Result<(), Refusal> {
        match self.0.keys().next() {
            Some(k) => Err(Refusal::UnknownKey(shown(k))),
            None => Ok(()),
        }
    }

    /// Whether the line has `key`: for a line that says one of two things, each with keys of its own.
    pub(super) fn has(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }

    fn take(&mut self, key: &'static str) -> Result<Value, Refusal> {
        self.0.remove(key).ok_or(Refusal::Missing(key))
    }

    /// The value, or the reason beside its `null`. A reason beside a value stays behind and is refused as unknown.
    fn take_reading<T>(
        &mut self,
        key: &'static str,
        read: impl Fn(&Value) -> Option<T>,
    ) -> Result<Reading<T>, Refusal> {
        match self.take(key)? {
            Value::Null => {
                let word = self.0.remove(&why(key));
                let reason = word.as_ref().and_then(Value::as_str).and_then(Unread::of);
                Ok(Err(reason.ok_or(Refusal::Value(key))?))
            }
            v => Ok(Ok(read(&v).ok_or(Refusal::Value(key))?)),
        }
    }

    pub(super) fn string(&mut self, key: &'static str) -> Result<String, Refusal> {
        self.opt_string(key)?.ok_or(Refusal::Value(key))
    }
    pub(super) fn opt_string(&mut self, key: &'static str) -> Result<Option<String>, Refusal> {
        match self.take(key)? {
            Value::Null => Ok(None),
            Value::String(s) => Ok(Some(s)),
            _ => Err(Refusal::Value(key)),
        }
    }
    pub(super) fn typed<T>(
        &mut self,
        key: &'static str,
        read: impl Fn(&str) -> Option<T>,
    ) -> Result<T, Refusal> {
        read(&self.string(key)?).ok_or(Refusal::Value(key))
    }
    pub(super) fn opt_typed<T>(
        &mut self,
        key: &'static str,
        read: impl Fn(&str) -> Option<T>,
    ) -> Result<Option<T>, Refusal> {
        self.opt_string(key)?
            .map(|s| read(&s).ok_or(Refusal::Value(key)))
            .transpose()
    }
    pub(super) fn num(&mut self, key: &'static str) -> Result<u64, Refusal> {
        self.take(key)?.as_u64().ok_or(Refusal::Value(key))
    }
    pub(super) fn small(&mut self, key: &'static str) -> Result<u32, Refusal> {
        u32::try_from(self.num(key)?).map_err(|_| Refusal::Value(key))
    }
    pub(super) fn flag(&mut self, key: &'static str) -> Result<bool, Refusal> {
        self.take(key)?.as_bool().ok_or(Refusal::Value(key))
    }
    pub(super) fn opt_int(&mut self, key: &'static str) -> Result<Option<i32>, Refusal> {
        match self.take(key)? {
            Value::Null => Ok(None),
            v => int(&v).map(Some).ok_or(Refusal::Value(key)),
        }
    }
    pub(super) fn int_reading(&mut self, key: &'static str) -> Result<Reading<i32>, Refusal> {
        self.take_reading(key, int)
    }
    pub(super) fn reading(&mut self, key: &'static str) -> Result<Reading<u64>, Refusal> {
        self.take_reading(key, Value::as_u64)
    }
    /// A reading that came with version `since`; a line from before did not have it.
    pub(super) fn reading_since(
        &mut self,
        since: u64,
        key: &'static str,
    ) -> Result<Reading<u64>, Refusal> {
        if self.1 < since {
            return Ok(Err(Unread::NotOffered));
        }
        self.reading(key)
    }
    pub(super) fn word_reading<T>(
        &mut self,
        key: &'static str,
        read: impl Fn(&str) -> Option<T>,
    ) -> Result<Reading<T>, Refusal> {
        self.take_reading(key, |v| v.as_str().and_then(&read))
    }
    pub(super) fn hundredths(&mut self, key: &'static str) -> Result<Reading<Hundredths>, Refusal> {
        self.take_reading(key, |v| {
            let h = (v.as_f64()? * 100.0).round();
            (0.0..=f64::from(u32::MAX))
                .contains(&h)
                .then_some(Hundredths(h as u32))
        })
    }
    pub(super) fn answer(&mut self, key: &'static str) -> Result<Answer, Refusal> {
        let v = self.take(key)?;
        let status = v
            .as_u64()
            .filter(|n| (100..=599).contains(n))
            .and_then(|n| u16::try_from(n).ok());
        status
            .map(Answer::Status)
            .or_else(|| v.as_str().and_then(AnswerWord::of).map(Answer::Word))
            .ok_or(Refusal::Value(key))
    }
}

fn int(v: &Value) -> Option<i32> {
    v.as_i64().and_then(|n| i32::try_from(n).ok())
}
