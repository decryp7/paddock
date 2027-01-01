//! Takes the events out of a NetTrace file, as far as the library writes it. Debrief's importer is the product's reader and has its own tests; this
//! one is a second pair of eyes that shares no line with the writer.

pub struct Event {
    pub provider: String,
    pub id: u32,
    pub version: u32,
    pub payload: Vec<u8>,
}

pub struct Container {
    pub ticks_per_second: i64,
    pub pointer_bytes: u32,
    pub process: u32,
    pub events: Vec<Event>,
}

struct Bytes<'a>(&'a [u8], usize);

impl<'a> Bytes<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let part = self
            .0
            .get(self.1..self.1 + n)
            .ok_or_else(|| format!("the file ends at {} of {}", self.0.len(), self.1 + n))?;
        self.1 += n;
        Ok(part)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn i64(&mut self) -> Result<i64, String> {
        Ok(i64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn var(&mut self) -> Result<u64, String> {
        let (mut value, mut shift) = (0u64, 0);
        loop {
            let b = self.u8()?;
            value |= u64::from(b & 0x7f).checked_shl(shift).ok_or("a number with too many bytes")?;
            if b & 0x80 == 0 {
                return Ok(value);
            }
            shift += 7;
        }
    }
    fn text(&mut self) -> Result<String, String> {
        let mut units = Vec::new();
        loop {
            match u16::from_le_bytes(self.take(2)?.try_into().unwrap()) {
                0 => return String::from_utf16(&units).map_err(|e| e.to_string()),
                u => units.push(u),
            }
        }
    }
    fn expect(&mut self, tags: &[u8]) -> Result<(), String> {
        let at = self.1;
        let found = self.take(tags.len())?;
        if found == tags {
            Ok(())
        } else {
            Err(format!("{found:?} instead of {tags:?} at {at}"))
        }
    }
}

/// The rows of a block: metadata id and payload.
fn rows(block: &[u8]) -> Result<Vec<(u32, Vec<u8>)>, String> {
    let header = u16::from_le_bytes(block.get(..2).ok_or("an empty block")?.try_into().unwrap());
    let (mut b, mut rows) = (Bytes(block, usize::from(header)), Vec::new());
    let (mut id, mut length) = (0, 0);
    while b.1 < block.len() {
        let flags = b.u8()?;
        if flags & 1 != 0 {
            id = b.var()? as u32;
        }
        if flags & 2 != 0 {
            for _ in 0..3 {
                b.var()?;
            }
        }
        for bit in [4, 8] {
            if flags & bit != 0 {
                b.var()?;
            }
        }
        b.var()?; // time
        if flags & 0x80 != 0 {
            length = b.var()? as usize;
        }
        rows.push((id, b.take(length)?.to_vec()));
    }
    Ok(rows)
}

pub fn read(file: &[u8]) -> Result<Container, String> {
    let mut b = Bytes(file, 0);
    b.expect(b"Nettrace")?;
    b.expect(&20u32.to_le_bytes())?;
    b.expect(b"!FastSerialization.1")?;
    let (mut types, mut events) = (std::collections::HashMap::new(), Vec::new());
    let (mut ticks_per_second, mut pointer_bytes, mut process) = (0, 0, 0);
    loop {
        if b.u8()? == 1 {
            break;
        }
        b.expect(&[5, 1])?;
        b.take(8)?;
        let length = b.u32()? as usize;
        let name = b.take(length)?.to_vec();
        b.expect(&[6])?;
        if name == b"Trace" {
            b.take(24)?;
            ticks_per_second = b.i64()?;
            (pointer_bytes, process) = (b.u32()?, b.u32()?);
            b.take(8)?;
        } else {
            let length = b.u32()? as usize;
            b.take(b.1.next_multiple_of(4) - b.1)?;
            let block = b.take(length)?;
            if name == b"MetadataBlock" {
                for (_, row) in rows(block)? {
                    let mut m = Bytes(&row, 0);
                    let (number, provider, id) = (m.u32()?, m.text()?, m.u32()?);
                    m.text()?;
                    m.take(8)?;
                    types.insert(number, (provider, id, m.u32()?));
                }
            } else if name == b"EventBlock" {
                for (number, payload) in rows(block)? {
                    let (provider, id, version) = types
                        .get(&number)
                        .cloned()
                        .ok_or(format!("event type {number} was not described"))?;
                    events.push(Event {
                        provider,
                        id,
                        version,
                        payload,
                    });
                }
            }
        }
        b.expect(&[6])?;
    }
    if b.1 != file.len() {
        return Err(format!("{} bytes behind the end", file.len() - b.1));
    }
    Ok(Container {
        ticks_per_second,
        pointer_bytes,
        process,
        events,
    })
}
