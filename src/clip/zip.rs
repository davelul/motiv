//! Akkurat nok zip til å hente enkeltfiler ut av et arkiv på nettet uten å laste ned alt.

/// En fil i arkivet
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub method: u16,
    pub packed: u64,
    pub size: u64,
    /// Der filens eget hode begynner
    pub at: u64,
}

fn n16(b: &[u8], i: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?) as usize)
}
fn n32(b: &[u8], i: usize) -> Option<u64> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?) as u64)
}

/// Finner innholdsfortegnelsen i slutten av arkivet: (hvor den begynner, hvor lang den er).
pub fn directory(tail: &[u8]) -> Option<(u64, u64)> {
    let i = (0..tail.len().checked_sub(21)?).rev().find(|i| tail[*i..].starts_with(b"PK\x05\x06"))?;
    Some((n32(tail, i + 16)?, n32(tail, i + 12)?))
}

pub fn entries(dir: &[u8]) -> Option<Vec<Entry>> {
    let (mut out, mut i) = (vec![], 0);
    while dir.get(i..i + 4) == Some(b"PK\x01\x02") {
        let (n, extra, note) = (n16(dir, i + 28)?, n16(dir, i + 30)?, n16(dir, i + 32)?);
        out.push(Entry {
            name: String::from_utf8_lossy(dir.get(i + 46..i + 46 + n)?).into_owned(),
            method: n16(dir, i + 10)? as u16,
            packed: n32(dir, i + 20)?,
            size: n32(dir, i + 24)?,
            at: n32(dir, i + 42)?,
        });
        i += 46 + n + extra + note;
    }
    (!out.is_empty()).then_some(out)
}

/// Lengden på hodet foran innholdet.
pub fn head(b: &[u8]) -> Option<u64> {
    (b.starts_with(b"PK\x03\x04")).then_some(())?;
    Some((30 + n16(b, 26)? + n16(b, 28)?) as u64)
}

/// Trygg sti under mappen det pakkes ut i, eller None for mapper og stier som vil ut av den.
pub fn inside(name: &str) -> Option<std::path::PathBuf> {
    let n = name.replace('\\', "/");
    if n.is_empty() || n.ends_with('/') || n.starts_with('/') || n.contains(':') || n.split('/').any(|p| p == "..") {
        return None;
    }
    Some(n.split('/').collect())
}

pub fn unpack(e: &Entry, data: &[u8]) -> Option<Vec<u8>> {
    let out = match e.method {
        0 => data.to_vec(),
        8 => miniz_oxide::inflate::decompress_to_vec_with_limit(data, e.size as usize).ok()?,
        _ => return None,
    };
    (out.len() as u64 == e.size).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// «a/b.txt» med «hei hei hei hei», pakket av Python
    const ZIP: &[u8] = include_bytes!("test.zip");

    #[test]
    fn finds_and_unpacks() {
        let (at, len) = directory(ZIP).unwrap();
        let all = entries(&ZIP[at as usize..(at + len) as usize]).unwrap();
        let e = all.iter().find(|e| e.name == "a/b.txt").unwrap();
        let from = (e.at + head(&ZIP[e.at as usize..]).unwrap()) as usize;
        assert_eq!(unpack(e, &ZIP[from..from + e.packed as usize]).unwrap(), b"hei hei hei hei ".repeat(20));
        assert_eq!(all.len(), 2);
    }

    #[test]
    fn stays_inside() {
        assert!(inside("a/b.txt").is_some());
        for bad in ["../x", "a/../../x", "/x", "C:/x", "a\\..\\..\\x", "mappe/"] {
            assert!(inside(bad).is_none(), "{bad}");
        }
    }
}
