// 04_json_serde — 10k orders written as one JSON text and parsed again (no JSON in std)
use std::arch::x86_64::*;
use std::convert::TryFrom;

const N: usize = 10_000;
const WORDS: [&str; 8] = [
    "plain text", "say \"hi\"", "C:\\temp\\", "line\nbreak",
    "tab\there", "café au lait", "a/b & <c>", "\u{1}mark",
];

/// So many bytes of a text are looked at together. As many zeros follow each text, so that this works everywhere.
const BLOCK: usize = 64;

/// `note` is the place of the note in the buffer that holds all of them.
#[derive(Default)]
struct Order {
    id: u32,
    total: u32,
    qty: u32,
    note: u32,
    note_len: u32,
}

/// The letter after the backslash for a byte that has a short escape.
const ESCAPE: [u8; 256] = {
    let mut t = [0; 256];
    (t[b'"' as usize], t[b'\\' as usize], t[b'\n' as usize]) = (b'"', b'\\', b'n');
    (t[b'\t' as usize], t[b'\r' as usize], t[8], t[12]) = (b't', b'r', b'b', b'f');
    t
};

/// The byte for the letter after a backslash.
const UNESCAPE: [u8; 256] = {
    let mut t = [0; 256];
    let mut byte = 0;
    while byte < 256 {
        t[ESCAPE[byte] as usize] = byte as u8;
        byte += 1;
    }
    t[0] = 0;
    t[b'/' as usize] = b'/';
    t
};

fn block(text: &[u8], at: usize) -> &[u8; BLOCK] {
    text[at..].first_chunk().unwrap()
}

/// How many bytes come before the first that JSON escapes: a quote, a backslash or a control character.
fn plain_bytes(block: &[u8; BLOCK]) -> usize {
    // SAFETY: the block has 64 bytes; for processors with AVX-512.
    let escaped = unsafe {
        let bytes = _mm512_loadu_si512(block.as_ptr().cast());
        _mm512_cmpeq_epi8_mask(bytes, _mm512_set1_epi8(b'"' as i8))
            | _mm512_cmpeq_epi8_mask(bytes, _mm512_set1_epi8(b'\\' as i8))
            | _mm512_cmplt_epu8_mask(bytes, _mm512_set1_epi8(b' ' as i8))
    };
    escaped.trailing_zeros() as usize
}

// ---- writing ----

/// Adds the first `n` bytes of `bytes`: copying all of them is faster than copying the right number.
fn put_some<const M: usize>(out: &mut Vec<u8>, bytes: &[u8; M], n: usize) {
    let len = out.len();
    out.extend_from_slice(bytes);
    out.truncate(len + n);
}

fn put_int(out: &mut Vec<u8>, mut v: u32) {
    let mut digits = [0u8; 20];
    let mut first = 10;
    loop {
        first -= 1;
        digits[first] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    put_some::<10>(out, digits[first..].first_chunk().unwrap(), 10 - first);
}

/// Writes the string of `len` bytes at `at` of `text`.
fn put_string(out: &mut Vec<u8>, text: &[u8], mut at: usize, len: usize) {
    let end = at + len;
    out.push(b'"');
    loop {
        let bytes = block(text, at);
        let plain = plain_bytes(bytes);
        put_some(out, bytes, plain.min(end - at));
        at += plain;
        if at >= end {
            break;
        }
        if plain == BLOCK {
            continue;
        }
        let byte = text[at];
        at += 1;
        match ESCAPE[byte as usize] {
            0 => {
                let hex = b"0123456789abcdef";
                out.extend_from_slice(&[b'\\', b'u', b'0', b'0', hex[byte as usize >> 4], hex[byte as usize & 15]]);
            }
            letter => out.extend_from_slice(&[b'\\', letter]),
        }
    }
    out.push(b'"');
}

/// An order takes at most 64 bytes and 6 for each byte of the note; what is not used costs no memory.
fn encode(orders: &[Order], notes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(64 * orders.len() + 6 * notes.len() + BLOCK);
    out.extend_from_slice(b"{\"orders\":[");
    for (i, o) in orders.iter().enumerate() {
        if i > 0 {
            out.push(b',');
        }
        out.extend_from_slice(b"{\"id\":");
        put_int(&mut out, o.id);
        out.extend_from_slice(b",\"note\":");
        put_string(&mut out, notes, o.note as usize, o.note_len as usize);
        out.extend_from_slice(b",\"qty\":");
        put_int(&mut out, o.qty);
        out.extend_from_slice(b",\"total\":");
        put_int(&mut out, o.total);
        out.push(b'}');
    }
    out.extend_from_slice(b"]}");
    out
}

// ---- parsing ----

type Parsed<T> = Result<T, &'static str>;

/// Reads a text with zeros after it, which end every loop. Strings are decoded where they stand, as they
/// never get longer.
struct Reader<'a> {
    text: &'a mut [u8],
    at: usize,
}

impl Reader<'_> {
    #[inline(always)]
    fn take(&mut self) -> u8 {
        self.at += 1;
        self.text[self.at - 1]
    }

    #[inline(always)]
    fn skip_space(&mut self) {
        while matches!(self.text[self.at], b' ' | b'\n' | b'\t' | b'\r') {
            self.at += 1;
        }
    }

    /// Whether `c` comes next; if so, it is read.
    #[inline(always)]
    fn next_is(&mut self, c: u8) -> bool {
        self.skip_space();
        let found = self.text[self.at] == c;
        self.at += found as usize;
        found
    }

    #[inline(always)]
    fn expect(&mut self, c: u8) -> Parsed<()> {
        if self.next_is(c) { Ok(()) } else { Err("unexpected character") }
    }

    #[inline(always)]
    fn int(&mut self) -> Parsed<u32> {
        self.skip_space();
        let start = self.at;
        let mut v = 0u64;
        while self.text[self.at].is_ascii_digit() && v <= u32::MAX as u64 {
            v = v * 10 + (self.take() - b'0') as u64;
        }
        if self.at == start { Err("expected a number") } else { u32::try_from(v).map_err(|_| "number too large") }
    }

    fn hex4(&mut self) -> Parsed<u32> {
        (0..4).try_fold(0, |v, _| {
            let digit = (self.take() as char).to_digit(16).ok_or("bad \\u escape")?;
            Ok(v << 4 | digit)
        })
    }

    fn unicode(&mut self) -> Parsed<char> {
        let mut v = self.hex4()?;
        if (0xd800..0xdc00).contains(&v) && self.text[self.at..].starts_with(b"\\u") {
            self.at += 2;
            let low = self.hex4()?.wrapping_sub(0xdc00);
            v = if low < 0x400 { 0x10000 + ((v - 0xd800) << 10) + low } else { v };
        }
        char::from_u32(v).ok_or("lone surrogate")
    }

    /// Reads a string: where it begins and ends now.
    #[inline(always)]
    fn string(&mut self) -> Parsed<(usize, usize)> {
        self.expect(b'"')?;
        let start = self.at;
        let mut to = start;
        loop {
            let plain = plain_bytes(block(self.text, self.at));
            if to != self.at {
                self.text.copy_within(self.at..self.at + plain, to);
            }
            to += plain;
            self.at += plain;
            if plain == BLOCK {
                continue;
            }
            match self.take() {
                b'"' => return Ok((start, to)),
                b'\\' => {}
                _ => return Err("string without an end"),
            }
            let letter = self.take();
            match UNESCAPE[letter as usize] {
                0 if letter == b'u' => to += self.unicode()?.encode_utf8(&mut self.text[to..]).len(),
                0 => return Err("unknown escape"),
                byte => {
                    self.text[to] = byte;
                    to += 1;
                }
            }
        }
    }

    #[inline(always)]
    fn order(&mut self) -> Parsed<Order> {
        let mut o = Order::default();
        self.expect(b'{')?;
        if self.next_is(b'}') {
            return Ok(o);
        }
        loop {
            let (start, end) = self.string()?;
            self.expect(b':')?;
            match &self.text[start..end] {
                b"id" => o.id = self.int()?,
                b"total" => o.total = self.int()?,
                b"qty" => o.qty = self.int()?,
                b"note" => {
                    let (start, end) = self.string()?;
                    (o.note, o.note_len) = (start as u32, (end - start) as u32);
                }
                _ => return Err("unknown key"),
            }
            if !self.next_is(b',') {
                break;
            }
        }
        self.expect(b'}')?;
        Ok(o)
    }
}

/// The notes of the orders are in `text` afterwards.
fn decode(text: &mut Vec<u8>) -> Parsed<Vec<Order>> {
    let len = text.len();
    text.resize(len + BLOCK, 0);
    let mut r = Reader { text, at: 0 };
    let mut orders = Vec::new();
    r.expect(b'{')?;
    let (start, end) = r.string()?;
    if &r.text[start..end] != b"orders" {
        return Err("unknown key");
    }
    r.expect(b':')?;
    r.expect(b'[')?;
    if !r.next_is(b']') {
        loop {
            orders.push(r.order()?);
            if !r.next_is(b',') {
                break;
            }
        }
        r.expect(b']')?;
    }
    r.expect(b'}')?;
    r.skip_space();
    if r.at == len { Ok(orders) } else { Err("text after the end") }
}

fn main() {
    let mut rng: u64 = 4861952;
    let mut lcg = || {
        rng = (rng * 1103515245 + 12345) % 2147483648;
        rng as u32
    };
    let mut notes = Vec::with_capacity(32 * N + BLOCK);
    let made: Vec<Order> = (0..N)
        .map(|_| {
            let (id, total, qty) = (lcg() % 1000000, lcg() % 100000, lcg() % 8 + 1);
            let note = notes.len();
            notes.extend_from_slice(WORDS[(lcg() / 256 % 8) as usize].as_bytes());
            notes.extend_from_slice(b", ");
            notes.extend_from_slice(WORDS[(lcg() / 256 % 8) as usize].as_bytes());
            Order { id, total, qty, note: note as u32, note_len: (notes.len() - note) as u32 }
        })
        .collect();
    notes.resize(notes.len() + BLOCK, 0);

    let mut text = encode(&made, &notes);
    let mut cs = text.len() as i64;
    for o in decode(&mut text).expect("invalid JSON") {
        cs += 2 * (o.id as i64 + o.total as i64 + o.qty as i64 * 17) + o.note_len as i64;
        cs += text[(o.note + o.note_len) as usize - 1] as i64;
    }
    println!("CHECKSUM={cs}");
}
