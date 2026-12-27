//! WOFF and WOFF2 containers, unwrapped to the sfnt (TrueType/OpenType)
//! bytes the shaper and the PDF backend read.
//!
//! Font files are document resources, hence untrusted: every offset and
//! length is checked against the file, and the decoded size is capped so
//! that a small file cannot ask for gigabytes ("decompression bomb").

use std::fmt;

/// Largest font a WOFF file may decode to. Real fonts stop around 30 MiB
/// (large CJK families); the WOFF header could otherwise claim up to 4 GiB.
const MAX_SFNT_SIZE: usize = 64 * 1024 * 1024;

const WOFF1_HEADER: usize = 44;
const WOFF1_ENTRY: usize = 20;
const SFNT_HEADER: usize = 12;
const SFNT_ENTRY: usize = 16;

/// Why a WOFF or WOFF2 file was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WoffError {
    /// The file ends before the data its header announces.
    Truncated,
    /// A header field holds a value the format forbids.
    InvalidHeader,
    /// A table lies outside the file, appears twice, or is inconsistent.
    InvalidTable,
    /// The decoded font would exceed [`MAX_SFNT_SIZE`].
    TooLarge,
    /// A compressed table does not inflate to its announced length.
    CorruptData,
}

impl fmt::Display for WoffError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            WoffError::Truncated => "the file is truncated",
            WoffError::InvalidHeader => "invalid header",
            WoffError::InvalidTable => "invalid table directory",
            WoffError::TooLarge => "the decoded font would be larger than 64 MiB",
            WoffError::CorruptData => "corrupt compressed data",
        })
    }
}

/// The container a font file uses, told from its first four bytes: the
/// extension and the CSS `format()` hint are not reliable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Container {
    Sfnt,
    Woff,
    Woff2,
}

impl Container {
    pub fn detect(data: &[u8]) -> Container {
        match data.get(..4) {
            Some(b"wOFF") => Container::Woff,
            Some(b"wOF2") => Container::Woff2,
            _ => Container::Sfnt,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Container::Sfnt => "sfnt",
            Container::Woff => "WOFF",
            Container::Woff2 => "WOFF2",
        }
    }
}

/// Returns sfnt bytes for a font file: `data` itself unless it is a WOFF
/// or WOFF2 container, which is decoded.
pub fn into_sfnt(data: Vec<u8>) -> Result<Vec<u8>, WoffError> {
    match Container::detect(&data) {
        Container::Sfnt => Ok(data),
        Container::Woff => decode_woff1(&data),
        Container::Woff2 => decode_woff2(&data),
    }
}

/// Big-endian reads that fail instead of panicking past the end.
struct Reader<'a> {
    data: &'a [u8],
}

impl Reader<'_> {
    fn u16(&self, at: usize) -> Result<u16, WoffError> {
        let bytes = self.data.get(at..at + 2).ok_or(WoffError::Truncated)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn u32(&self, at: usize) -> Result<u32, WoffError> {
        let bytes = self.data.get(at..at + 4).ok_or(WoffError::Truncated)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    /// A 32-bit field used as an offset or a length.
    fn size(&self, at: usize) -> Result<usize, WoffError> {
        usize::try_from(self.u32(at)?).map_err(|_| WoffError::TooLarge)
    }
}

struct Table {
    tag: [u8; 4],
    offset: usize,
    compressed: usize,
    original: usize,
    checksum: u32,
}

fn round4(value: usize) -> usize {
    value.saturating_add(3) & !3
}

/// Decodes a WOFF 1.0 file (<https://www.w3.org/TR/WOFF/>): an sfnt whose
/// tables are individually zlib-compressed.
fn decode_woff1(data: &[u8]) -> Result<Vec<u8>, WoffError> {
    let reader = Reader { data };
    if data.len() < WOFF1_HEADER {
        return Err(WoffError::Truncated);
    }
    let flavor = reader.u32(4)?;
    let table_count = usize::from(reader.u16(12)?);
    // "The reserved field must be zero": a conforming reader rejects
    // anything else.
    if table_count == 0 || reader.u16(14)? != 0 {
        return Err(WoffError::InvalidHeader);
    }
    // Both sizes are informative here: what is allocated below derives
    // from the table directory, which is validated entry by entry.
    if reader.size(8)? > data.len() {
        return Err(WoffError::Truncated);
    }
    if reader.size(16)? > MAX_SFNT_SIZE {
        return Err(WoffError::TooLarge);
    }

    let mut tables = Vec::with_capacity(table_count);
    let mut total = SFNT_HEADER + table_count * SFNT_ENTRY;
    for index in 0..table_count {
        let entry = WOFF1_HEADER + index * WOFF1_ENTRY;
        let table = Table {
            tag: reader.u32(entry)?.to_be_bytes(),
            offset: reader.size(entry + 4)?,
            compressed: reader.size(entry + 8)?,
            original: reader.size(entry + 12)?,
            checksum: reader.u32(entry + 16)?,
        };
        let end = table
            .offset
            .checked_add(table.compressed)
            .ok_or(WoffError::InvalidTable)?;
        // A table is stored either verbatim or compressed to less than
        // its original size, never expanded.
        if end > data.len() || table.compressed > table.original {
            return Err(WoffError::InvalidTable);
        }
        // The running total bounds every later allocation, however many
        // tables the directory lists and whatever lengths they claim.
        total = total
            .checked_add(round4(table.original))
            .filter(|total| *total <= MAX_SFNT_SIZE)
            .ok_or(WoffError::TooLarge)?;
        tables.push(table);
    }
    // The sfnt directory is sorted by tag; WOFF asks for the same order
    // but nothing downstream should depend on the file honoring it.
    tables.sort_by_key(|table| table.tag);
    if tables.windows(2).any(|pair| pair[0].tag == pair[1].tag) {
        return Err(WoffError::InvalidTable);
    }

    let mut out = Vec::with_capacity(total);
    // Offset table: binary-search hints derive from the table count.
    let entry_selector = table_count.ilog2();
    let search_range = (1usize << entry_selector) * SFNT_ENTRY;
    out.extend_from_slice(&flavor.to_be_bytes());
    for field in [
        table_count,
        search_range,
        entry_selector as usize,
        table_count * SFNT_ENTRY - search_range,
    ] {
        // Truncation would only show past 4095 tables, where these
        // hints mean nothing anyway; real fonts have a few dozen.
        out.extend_from_slice(&(field as u16).to_be_bytes());
    }
    let mut offset = SFNT_HEADER + table_count * SFNT_ENTRY;
    for table in &tables {
        out.extend_from_slice(&table.tag);
        out.extend_from_slice(&table.checksum.to_be_bytes());
        // Bounded by `MAX_SFNT_SIZE`, far below 4 GiB.
        out.extend_from_slice(&(offset as u32).to_be_bytes());
        out.extend_from_slice(&(table.original as u32).to_be_bytes());
        offset += round4(table.original);
    }
    for table in &tables {
        let source = &data[table.offset..table.offset + table.compressed];
        let start = out.len();
        if table.compressed == table.original {
            out.extend_from_slice(source);
        } else {
            out.resize(start + table.original, 0);
            inflate(source, &mut out[start..])?;
        }
        out.resize(start + round4(table.original), 0);
    }
    Ok(out)
}

/// Inflates a zlib stream that must fill `output` exactly. The output
/// slice is the hard bound: a stream that would expand further fails.
fn inflate(input: &[u8], output: &mut [u8]) -> Result<(), WoffError> {
    let mut stream = flate2::Decompress::new(true);
    match stream.decompress(input, output, flate2::FlushDecompress::Finish) {
        Ok(flate2::Status::StreamEnd) if stream.total_out() == output.len() as u64 => Ok(()),
        _ => Err(WoffError::CorruptData),
    }
}

/// Decodes a WOFF 2.0 file (<https://www.w3.org/TR/WOFF2/>): Brotli plus
/// transforms of the glyph tables, undone by the `wuff` crate (a port of
/// Google's reference decoder, which bounds its own allocations by the
/// file size and an absolute maximum).
fn decode_woff2(data: &[u8]) -> Result<Vec<u8>, WoffError> {
    let reader = Reader { data };
    if reader.size(16)? > MAX_SFNT_SIZE {
        return Err(WoffError::TooLarge);
    }
    // The decoder is third-party code fed untrusted bytes: a bug there
    // must fail this font, not the whole render.
    let decoded = std::panic::catch_unwind(|| wuff::decompress_woff2(data))
        .map_err(|_| WoffError::CorruptData)?
        .map_err(|_| WoffError::CorruptData)?;
    if decoded.len() > MAX_SFNT_SIZE {
        return Err(WoffError::TooLarge);
    }
    Ok(decoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A WOFF1 file holding the given tables, each compressed or stored.
    fn woff1(tables: &[(&[u8; 4], &[u8], bool)]) -> Vec<u8> {
        let mut directory = Vec::new();
        let mut payload = Vec::new();
        let data_start = WOFF1_HEADER + tables.len() * WOFF1_ENTRY;
        for (tag, data, compress) in tables {
            let stored = if *compress {
                let mut out = vec![0u8; data.len() + 64];
                let mut stream = flate2::Compress::new(flate2::Compression::best(), true);
                stream
                    .compress(data, &mut out, flate2::FlushCompress::Finish)
                    .unwrap();
                out.truncate(stream.total_out() as usize);
                out
            } else {
                data.to_vec()
            };
            directory.extend_from_slice(*tag);
            directory.extend_from_slice(&((data_start + payload.len()) as u32).to_be_bytes());
            directory.extend_from_slice(&(stored.len() as u32).to_be_bytes());
            directory.extend_from_slice(&(data.len() as u32).to_be_bytes());
            directory.extend_from_slice(&0xdead_beef_u32.to_be_bytes());
            payload.extend_from_slice(&stored);
            payload.resize(round4(payload.len()), 0);
        }
        let mut file = Vec::new();
        file.extend_from_slice(b"wOFF");
        file.extend_from_slice(&0x0001_0000_u32.to_be_bytes());
        file.extend_from_slice(&((data_start + payload.len()) as u32).to_be_bytes());
        file.extend_from_slice(&(tables.len() as u16).to_be_bytes());
        file.extend_from_slice(&[0; 2]);
        file.extend_from_slice(&[0; 4]); // totalSfntSize, informative
        file.resize(WOFF1_HEADER, 0);
        file.extend_from_slice(&directory);
        file.extend_from_slice(&payload);
        file
    }

    fn set_u32(file: &mut [u8], at: usize, value: u32) {
        file[at..at + 4].copy_from_slice(&value.to_be_bytes());
    }

    #[test]
    fn detects_containers_by_signature() {
        assert_eq!(Container::detect(b"wOFF...."), Container::Woff);
        assert_eq!(Container::detect(b"wOF2...."), Container::Woff2);
        assert_eq!(Container::detect(&[0, 1, 0, 0, 0]), Container::Sfnt);
        assert_eq!(Container::detect(b"OTTO"), Container::Sfnt);
        assert_eq!(Container::detect(b"wO"), Container::Sfnt);
        // Plain fonts pass through untouched.
        assert_eq!(into_sfnt(b"OTTO-data".to_vec()).unwrap(), b"OTTO-data");
    }

    #[test]
    fn rebuilds_the_sfnt_directory() {
        let long = [7u8; 300];
        let file = woff1(&[(b"zzzz", &long, true), (b"aaaa", b"abcde", false)]);
        let sfnt = into_sfnt(file).unwrap();
        let reader = Reader { data: &sfnt };
        assert_eq!(reader.u32(0).unwrap(), 0x0001_0000);
        assert_eq!(reader.u16(4).unwrap(), 2, "numTables");
        assert_eq!(reader.u16(6).unwrap(), 32, "searchRange");
        assert_eq!(reader.u16(8).unwrap(), 1, "entrySelector");
        assert_eq!(reader.u16(10).unwrap(), 0, "rangeShift");
        // Sorted by tag, whatever the order in the file.
        assert_eq!(&sfnt[12..16], b"aaaa");
        assert_eq!(reader.u32(16).unwrap(), 0xdead_beef);
        assert_eq!(
            reader.u32(20).unwrap(),
            44,
            "first table follows the directory"
        );
        assert_eq!(reader.u32(24).unwrap(), 5);
        assert_eq!(&sfnt[44..49], b"abcde");
        assert_eq!(&sfnt[49..52], [0; 3], "padded to four bytes");
        assert_eq!(&sfnt[28..32], b"zzzz");
        assert_eq!(reader.u32(36).unwrap(), 52);
        assert_eq!(reader.u32(40).unwrap(), 300);
        assert_eq!(&sfnt[52..352], long);
        assert_eq!(sfnt.len(), 352);
    }

    #[test]
    fn rejects_malformed_files() {
        let table = [1u8; 200];
        let valid = woff1(&[(b"aaaa", &table, true), (b"bbbb", b"1234", false)]);
        assert!(into_sfnt(valid.clone()).is_ok());
        let entry = WOFF1_HEADER;

        for cut in [4, 10, WOFF1_HEADER - 1, WOFF1_HEADER + 5, valid.len() - 1] {
            assert!(into_sfnt(valid[..cut].to_vec()).is_err(), "cut at {cut}");
        }

        let mut file = valid.clone();
        file[12..14].copy_from_slice(&0u16.to_be_bytes());
        assert_eq!(into_sfnt(file), Err(WoffError::InvalidHeader), "no table");

        let mut file = valid.clone();
        file[15] = 1;
        assert_eq!(into_sfnt(file), Err(WoffError::InvalidHeader), "reserved");

        let mut file = valid.clone();
        set_u32(&mut file, entry + 4, u32::MAX - 2);
        assert_eq!(into_sfnt(file), Err(WoffError::InvalidTable), "offset");

        let mut file = valid.clone();
        set_u32(&mut file, entry + 8, 100_000);
        assert_eq!(into_sfnt(file), Err(WoffError::InvalidTable), "length");

        // A stored table cannot be longer than its original.
        let mut file = valid.clone();
        set_u32(&mut file, entry + WOFF1_ENTRY + 12, 2);
        assert_eq!(into_sfnt(file), Err(WoffError::InvalidTable), "expansion");

        let mut file = valid.clone();
        file[entry + WOFF1_ENTRY..entry + WOFF1_ENTRY + 4].copy_from_slice(b"aaaa");
        assert_eq!(into_sfnt(file), Err(WoffError::InvalidTable), "duplicate");

        // The stream inflates to 200 bytes, not 201, and not 199.
        for wrong in [199, 201] {
            let mut file = valid.clone();
            set_u32(&mut file, entry + 12, wrong);
            assert_eq!(into_sfnt(file), Err(WoffError::CorruptData), "{wrong}");
        }

        let mut file = valid.clone();
        let data = WOFF1_HEADER + 2 * WOFF1_ENTRY;
        file[data + 4] ^= 0xff;
        assert_eq!(into_sfnt(file), Err(WoffError::CorruptData), "bit flip");
    }

    #[test]
    fn refuses_decompression_bombs() {
        let table = [0u8; 4096];
        let valid = woff1(&[(b"aaaa", &table, true)]);
        // The header claims a huge font.
        let mut file = valid.clone();
        set_u32(&mut file, 16, u32::MAX);
        assert_eq!(into_sfnt(file), Err(WoffError::TooLarge));
        // A table claims a huge original length: refused before allocating.
        let mut file = valid.clone();
        set_u32(&mut file, WOFF1_HEADER + 12, 0xffff_fff0);
        assert_eq!(into_sfnt(file), Err(WoffError::TooLarge));
        // Many tables each under the limit, together over it.
        let count = 40;
        let mut file = Vec::new();
        file.extend_from_slice(b"wOFF");
        file.extend_from_slice(&[0, 1, 0, 0]);
        file.extend_from_slice(&[0; 4]);
        file.extend_from_slice(&(count as u16).to_be_bytes());
        file.resize(WOFF1_HEADER, 0);
        for index in 0..count {
            file.extend_from_slice(&[b'a' + index as u8, b'a', b'a', b'a']);
            file.extend_from_slice(&(WOFF1_HEADER as u32).to_be_bytes());
            file.extend_from_slice(&1u32.to_be_bytes());
            file.extend_from_slice(&(2 * 1024 * 1024u32).to_be_bytes());
            file.extend_from_slice(&[0; 4]);
        }
        assert_eq!(into_sfnt(file), Err(WoffError::TooLarge));
        // WOFF2 announces its size at the same place.
        let mut file = b"wOF2".to_vec();
        file.resize(48, 0);
        set_u32(&mut file, 16, 0x7fff_ffff);
        assert_eq!(into_sfnt(file), Err(WoffError::TooLarge));
    }

    fn woff2_fixture() -> Vec<u8> {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fonts/DejaVuSans-subset.woff2"
        );
        std::fs::read(path).expect("bundled WOFF2 font")
    }

    #[test]
    fn decodes_woff2_to_a_font_the_shaper_reads() {
        let sfnt = into_sfnt(woff2_fixture()).unwrap();
        assert_eq!(&sfnt[..4], [0, 1, 0, 0], "TrueType outlines");
        let face = rustybuzz::Face::from_slice(&sfnt, 0).expect("a valid sfnt");
        assert_eq!(face.units_per_em(), 2048);
        // The glyph table was transformed in the file: outlines are back.
        let glyph = face.glyph_index('g').expect("a subset glyph");
        assert!(face.glyph_bounding_box(glyph).is_some());
    }

    /// Damaged files must come back as errors (or as some font), whatever
    /// the decoder makes of them: never as a panic or a huge allocation.
    #[test]
    fn damaged_woff2_never_panics() {
        let valid = woff2_fixture();
        let mut seed = 0x2545_f491_u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as usize
        };
        for round in 0..400 {
            let mut file = valid.clone();
            if round % 5 == 0 {
                file.truncate(next() % valid.len());
            } else {
                // Every other round aims at the header and the directory.
                let span = if round % 2 == 0 { 300 } else { valid.len() };
                for _ in 0..=round % 3 {
                    let at = next() % span;
                    file[at] = next() as u8;
                }
            }
            if let Ok(sfnt) = into_sfnt(file) {
                assert!(sfnt.len() <= MAX_SFNT_SIZE);
            }
        }
    }

    #[test]
    fn garbage_woff2_is_an_error_not_a_panic() {
        let mut file = b"wOF2".to_vec();
        assert_eq!(into_sfnt(file.clone()), Err(WoffError::Truncated));
        file.extend((0..400u32).map(|i| (i * 31 % 251) as u8));
        set_u32(&mut file, 16, 1000);
        assert_eq!(into_sfnt(file), Err(WoffError::CorruptData));
    }
}
