//! HTTP/1.1 message boundaries for the connection kernel: where a request ends, not what it means.
//!
//! `std.net.http` parses and validates the message itself. The kernel only has to know when a
//! whole one has arrived, so anything ambiguous (two lengths, a length next to a transfer coding,
//! a malformed chunk) is handed over at once and `std.net.http` answers it with an error.

/// How the body that follows a request head is delimited.
#[derive(Debug, PartialEq, Eq)]
pub enum Framing {
    /// `Content-Length` (0 when there is none).
    Length(usize),
    Chunked,
    /// Not safely delimited: the server must refuse the request.
    Reject,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Head {
    pub framing: Framing,
    /// The client waits for `100 Continue` before it sends the body.
    pub expects_continue: bool,
}

fn trim(mut b: &[u8]) -> &[u8] {
    while let [b' ' | b'\t', rest @ ..] = b {
        b = rest;
    }
    while let [rest @ .., b' ' | b'\t'] = b {
        b = rest;
    }
    b
}

fn decimal(b: &[u8]) -> Option<usize> {
    if b.is_empty() || !b.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(b).ok()?.parse().ok()
}

pub fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    let first = *needle.first()?;
    let mut at = from;
    while at + needle.len() <= hay.len() {
        let last = hay.len() - needle.len() + 1;
        at += hay[at..last].iter().position(|&b| b == first)?;
        if hay[at..].starts_with(needle) {
            return Some(at);
        }
        at += 1;
    }
    None
}

/// Read the framing headers of `head` (request line and header lines, without the blank line).
pub fn read_head(head: &[u8]) -> Head {
    let mut length = None;
    let mut chunked = false;
    let mut reject = false;
    let mut expects_continue = false;
    let mut lines = head
        .split(|&b| b == b'\n')
        .map(|l| l.strip_suffix(b"\r").unwrap_or(l));
    let http11 = lines.next().is_some_and(|l| l.ends_with(b"HTTP/1.1"));
    for line in lines {
        let Some(colon) = line.iter().position(|&b| b == b':') else {
            reject = true;
            continue;
        };
        let (name, value) = (&line[..colon], trim(&line[colon + 1..]));
        if trim(name).eq_ignore_ascii_case(b"content-length") {
            reject |= length.is_some();
            length = decimal(value);
            reject |= length.is_none();
        } else if trim(name).eq_ignore_ascii_case(b"transfer-encoding") {
            reject |= chunked || !value.eq_ignore_ascii_case(b"chunked");
            chunked = true;
        } else if name.eq_ignore_ascii_case(b"expect") {
            expects_continue = http11 && value.eq_ignore_ascii_case(b"100-continue");
        }
    }
    let framing = match (reject || (chunked && length.is_some()), chunked) {
        (true, _) => Framing::Reject,
        (false, true) => Framing::Chunked,
        (false, false) => Framing::Length(length.unwrap_or(0)),
    };
    Head {
        framing,
        expects_continue,
    }
}

const MAX_SIZE_LINE: usize = 1024;
const MAX_TRAILERS: usize = 8192;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Size,
    Data(usize),
    Trailers,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Scan {
    More,
    /// Offset just past the message.
    Done(usize),
    Bad(&'static str),
}

/// Incremental scanner for a chunked body. Every byte is looked at once, however the body is cut.
#[derive(Debug, Clone)]
pub struct Chunks {
    pos: usize,
    part: Part,
    body: usize,
}

impl Chunks {
    pub fn new(start: usize) -> Self {
        Self {
            pos: start,
            part: Part::Size,
            body: 0,
        }
    }

    /// Continue over `buf` (which starts where it did on the previous call). Decoded data goes to
    /// `sink` when there is one.
    pub fn advance(&mut self, buf: &[u8], max_body: usize, mut sink: Option<&mut Vec<u8>>) -> Scan {
        loop {
            match self.part {
                Part::Size => {
                    let window = &buf[self.pos..buf.len().min(self.pos + MAX_SIZE_LINE)];
                    let Some(nl) = window.iter().position(|&b| b == b'\n') else {
                        return if window.len() == MAX_SIZE_LINE {
                            Scan::Bad("400 chunk size line too long")
                        } else {
                            Scan::More
                        };
                    };
                    let Some(size) = window[..nl].strip_suffix(b"\r").and_then(chunk_size) else {
                        return Scan::Bad("400 malformed chunk size");
                    };
                    self.pos += nl + 1;
                    self.body = self.body.saturating_add(size);
                    if self.body > max_body {
                        return Scan::Bad("413 request body too large");
                    }
                    self.part = if size == 0 {
                        Part::Trailers
                    } else {
                        Part::Data(size)
                    };
                }
                Part::Data(size) => {
                    let end = self.pos + size;
                    if buf.len() < end + 2 {
                        return Scan::More;
                    }
                    if &buf[end..end + 2] != b"\r\n" {
                        return Scan::Bad("400 malformed chunk terminator");
                    }
                    if let Some(out) = sink.as_deref_mut() {
                        out.extend_from_slice(&buf[self.pos..end]);
                    }
                    self.pos = end + 2;
                    self.part = Part::Size;
                }
                Part::Trailers => {
                    let rest = &buf[self.pos..];
                    if rest.starts_with(b"\r\n") {
                        return Scan::Done(self.pos + 2);
                    }
                    let window = &rest[..rest.len().min(MAX_TRAILERS)];
                    return match find(window, b"\r\n\r\n", 0) {
                        Some(at) => Scan::Done(self.pos + at + 4),
                        None if window.len() == MAX_TRAILERS => Scan::Bad("400 trailers too large"),
                        None => Scan::More,
                    };
                }
            }
        }
    }
}

/// `1a` or `1a;name=value`. Signs, `0x`, blanks before the digits and control bytes are refused:
/// a proxy in front may read them differently.
fn chunk_size(line: &[u8]) -> Option<usize> {
    let digits = line.iter().take_while(|b| b.is_ascii_hexdigit()).count();
    let ext = trim(&line[digits..]);
    let clean = ext.is_empty() || (ext[0] == b';' && !ext.iter().any(|&b| b < 0x20 && b != b'\t'));
    if digits == 0 || digits > 15 || !clean {
        return None;
    }
    usize::from_str_radix(std::str::from_utf8(&line[..digits]).ok()?, 16).ok()
}

/// `Sun, 06 Nov 1994 08:49:37 GMT`
pub fn http_date(unix_secs: u64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (days, secs) = (unix_secs / 86_400, unix_secs % 86_400);
    // Civil date from a day count, with years starting in March so leap days come last.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!(
        "{}, {day:02} {} {year} {:02}:{:02}:{:02} GMT",
        DAYS[(days % 7) as usize],
        MONTHS[month as usize - 1],
        secs / 3600,
        secs / 60 % 60,
        secs % 60
    )
}

/// Whether `message` is an HTTP/1.1 request after which the connection surely stays open: nothing
/// about the connection is said, and no line could be read in two ways.
pub fn plainly_persistent(message: &[u8]) -> bool {
    let Some(end) = find(message, b"\r\n\r\n", 0) else {
        return false;
    };
    let head = &message[..end];
    let mut from = 0;
    let mut first = true;
    loop {
        let to = find(head, b"\r\n", from).unwrap_or(end);
        let line = &head[from..to];
        if line.iter().any(|&b| matches!(b, b'\r' | b'\n' | 0)) {
            return false;
        }
        let plain = if first {
            line.ends_with(b" HTTP/1.1")
        } else {
            let name = line.split(|&b| b == b':').next().unwrap_or_default();
            let token = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
            name.len() < line.len()
                && !name.is_empty()
                && name.iter().all(token)
                && !name.eq_ignore_ascii_case(b"connection")
                && !name.eq_ignore_ascii_case(b"upgrade")
        };
        if !plain {
            return false;
        }
        if to == end {
            return true;
        }
        first = false;
        from = to + 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn framing(headers: &str) -> Framing {
        read_head(format!("POST / HTTP/1.1\r\nHost: x\r\n{headers}").as_bytes()).framing
    }

    #[test]
    fn only_plain_requests_surely_keep_their_connection() {
        let yes = |s: &str| plainly_persistent(s.as_bytes());
        assert!(yes("GET / HTTP/1.1\r\nHost: x\r\n\r\n"));
        assert!(yes(
            "POST /a HTTP/1.1\r\nHost: x\r\nContent-Length: 2\r\n\r\nhi"
        ));
        for no in [
            "GET / HTTP/1.0\r\nHost: x\r\n\r\n",
            "GET / HTTP/1.1\r\nHost: x\r\nconnection: close\r\n\r\n",
            "GET / HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\n\r\n",
            "GET / HTTP/1.1\r\nHost: x\r\n folded\r\n\r\n",
            "GET / HTTP/1.1\r\nHost: x\nConnection: close\r\n\r\n",
            "GET / HTTP/1.1\r\nConnection : close\r\n\r\n",
            "GET / HTTP/1.1\nHost: x\n\n",
            "GET / HTTP/1.1\r\nHost: x\r\n",
        ] {
            assert!(!yes(no), "{no:?}");
        }
    }

    #[test]
    fn framing_headers_that_two_parsers_could_read_differently_are_rejected() {
        assert_eq!(framing("X: 1"), Framing::Length(0));
        assert_eq!(framing("content-LENGTH:  42 "), Framing::Length(42));
        assert_eq!(framing("Transfer-Encoding: Chunked"), Framing::Chunked);
        for bad in [
            "Content-Length: 5\r\nContent-Length: 5",
            "Content-Length: 5\r\nTransfer-Encoding: chunked",
            "Transfer-Encoding: chunked\r\nTransfer-Encoding: identity",
            "Transfer-Encoding: gzip, chunked",
            "Transfer-Encoding : chunked\r\nContent-Length: 3",
            "Content-Length: +5",
            "Content-Length: 5, 5",
            "Content-Length: -1",
            "Content-Length:",
            "Content-Length: 99999999999999999999999",
            "no colon here",
        ] {
            assert_eq!(framing(bad), Framing::Reject, "{bad}");
        }
    }

    #[test]
    fn expect_is_only_honoured_on_http_1_1() {
        assert!(read_head(b"PUT / HTTP/1.1\r\nExpect: 100-Continue").expects_continue);
        assert!(!read_head(b"PUT / HTTP/1.0\r\nExpect: 100-continue").expects_continue);
    }

    #[test]
    fn chunks_decode_the_same_however_the_bytes_arrive() {
        let wire = b"5\r\nhello\r\n6;a=\"b\"\r\n\0world\r\n0\r\nX: 1\r\n\r\nNEXT";
        let end = wire.len() - 4;
        for step in 1..=wire.len() {
            let mut c = Chunks::new(0);
            let mut done = None;
            for n in (step..wire.len() + step).step_by(step) {
                match c.advance(&wire[..n.min(wire.len())], 100, None) {
                    Scan::More => {}
                    Scan::Done(at) => {
                        done = Some(at);
                        break;
                    }
                    Scan::Bad(e) => panic!("{e}"),
                }
            }
            assert_eq!(done, Some(end), "step {step}");
        }
        let mut body = Vec::new();
        assert_eq!(
            Chunks::new(0).advance(wire, 100, Some(&mut body)),
            Scan::Done(end)
        );
        assert_eq!(body, b"hello\0world");
    }

    #[test]
    fn malformed_chunks_are_refused() {
        for (wire, why) in [
            (&b"xyz\r\n"[..], "400 malformed chunk size"),
            (b"-1\r\n", "400 malformed chunk size"),
            (b"+1\r\na\r\n", "400 malformed chunk size"),
            (b"0x5\r\nhello\r\n", "400 malformed chunk size"),
            (b" 5\r\nhello\r\n", "400 malformed chunk size"),
            (b"\r\n", "400 malformed chunk size"),
            (b"5\nhello\r\n", "400 malformed chunk size"),
            (b"5 5\r\nhello\r\n", "400 malformed chunk size"),
            (b"fffffffffffffffff\r\n", "400 malformed chunk size"),
            (b"5\r\nhelloXX", "400 malformed chunk terminator"),
            (b"65\r\n", "413 request body too large"),
        ] {
            let got = Chunks::new(0).advance(wire, 100, None);
            assert_eq!(got, Scan::Bad(why), "{:?}", String::from_utf8_lossy(wire));
        }
        let long = [b'0'; 2000];
        assert!(matches!(
            Chunks::new(0).advance(&long, 100, None),
            Scan::Bad(_)
        ));
    }

    #[test]
    fn dates_match_known_values() {
        assert_eq!(http_date(784_111_777), "Sun, 06 Nov 1994 08:49:37 GMT");
        assert_eq!(http_date(0), "Thu, 01 Jan 1970 00:00:00 GMT");
        assert_eq!(http_date(1_709_164_800), "Thu, 29 Feb 2024 00:00:00 GMT");
        assert_eq!(http_date(4_107_542_399), "Sun, 28 Feb 2100 23:59:59 GMT");
    }
}
