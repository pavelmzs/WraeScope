//! Чистый байтовый парсер `logs\Client.txt` PoE2 (без зависимостей от Windows).
//!
//! Формат строк проверен на реальном `Client.txt` (2.1 ГБ):
//! - вход в зону (включая возврат через портал!):
//!   `2026/12/30 21:03:45 16555296 2caa061b [DEBUG Client 26460] Generating level 80 area "MapWharf" with seed 2395909764`
//! - отключение:
//!   `2026/12/30 20:40:43 15173593 2d8e8fbb [INFO Client 26460] Abnormal disconnect: ...`
//! - граница запуска клиента:
//!   `***** LOG FILE OPENING *****`
//!
//! Защита: строгий PID-якорь (подделка в чате игнорируется), `from_utf8_lossy`, буфер неполной строки,
//! сброс при ротации (`file_len < offset`), поблочное обратное сканирование (до 8 МБ) для старта посреди карты.

/// Уникальный ключ инстанса карты/локации из `Client.txt`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ZoneKey {
    pub area_id: String,
    pub seed: u64,
}

impl ZoneKey {
    pub fn is_hideout(&self) -> bool {
        self.area_id.starts_with("Hideout")
    }

    pub fn is_logbook(&self) -> bool {
        self.area_id.starts_with("ExpeditionLogBook")
    }
}

/// Событие смены локации/сессии из `Client.txt`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ZoneEvent {
    Entered(ZoneKey),
    Disconnected,
}

const LOG_OPEN_MARKER: &str = "***** LOG FILE OPENING *****";
pub const BACKWARD_CHUNK: usize = 128 * 1024;
pub const MAX_BACKWARD_SCAN: usize = 8 * 1024 * 1024;

/// Разбирает одну полную строку `Client.txt`, привязанную к реальному `game_pid`.
/// Сообщения чата содержат `: ` и не начинаются с `] [DEBUG Client <pid>] Generating level `.
pub fn parse_line(line: &str, game_pid: u32) -> Option<ZoneEvent> {
    let line = line.trim_end_matches(['\r', '\n']);

    // Проверяем вход в зону: "... [DEBUG Client <pid>] Generating level <N> area "<id>" with seed <seed>"
    let dbg_tag = format!("[DEBUG Client {game_pid}] Generating level ");
    if let Some(pos) = line.find(&dbg_tag) {
        // Заголовок строки до `[DEBUG` не должен содержать двоеточие после префикса времени (защита от чата)
        // Реальный префикс PoE2: "YYYY/MM/DD HH:MM:SS <ms> <hex> "
        let prefix = &line[..pos];
        if is_valid_log_prefix(prefix) {
            let rest = &line[pos + dbg_tag.len()..];
            if let Some(key) = parse_generating_tail(rest) {
                return Some(ZoneEvent::Entered(key));
            }
        }
    }

    // Проверяем отключение: "... [INFO Client <pid>] Abnormal disconnect:"
    let info_tag = format!("[INFO Client {game_pid}] Abnormal disconnect:");
    if let Some(pos) = line.find(&info_tag) {
        if is_valid_log_prefix(&line[..pos]) {
            return Some(ZoneEvent::Disconnected);
        }
    }

    None
}

/// Проверяет, что префикс соответствует реальному заголовку строки PoE2, а не тексту чата.
fn is_valid_log_prefix(prefix: &str) -> bool {
    let mut parts = prefix.split_ascii_whitespace();
    let (Some(date), Some(time), Some(ms), Some(hex)) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    if parts.next().is_some() {
        return false;
    }
    date.len() == 10
        && date.as_bytes()[4] == b'/'
        && date.as_bytes()[7] == b'/'
        && time.len() == 8
        && time.as_bytes()[2] == b':'
        && time.as_bytes()[5] == b':'
        && ms.bytes().all(|b| b.is_ascii_digit())
        && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

fn parse_generating_tail(rest: &str) -> Option<ZoneKey> {
    // "<lvl> area \"<area_id>\" with seed <seed>"
    let after_area = rest.split_once(" area \"")?.1;
    let (area_id, after_quote) = after_area.split_once("\" with seed ")?;
    if area_id.is_empty() || area_id.contains('"') {
        return None;
    }
    let seed_str = after_quote.split_ascii_whitespace().next()?;
    let seed = seed_str.parse::<u64>().ok()?;
    Some(ZoneKey { area_id: area_id.to_string(), seed })
}

/// Потоковый байтовый парсер хвоста `Client.txt`.
pub struct LogTailer {
    game_pid: u32,
    pub offset: u64,
    partial: Vec<u8>,
}

impl LogTailer {
    pub fn new(game_pid: u32, start_offset: u64) -> Self {
        Self { game_pid, offset: start_offset, partial: Vec::new() }
    }

    pub fn set_pid(&mut self, game_pid: u32) {
        if self.game_pid != game_pid {
            self.game_pid = game_pid;
            self.partial.clear();
        }
    }

    /// Обработка ротации/уменьшения файла.
    pub fn sync_file_len(&mut self, file_len: u64) {
        if file_len < self.offset {
            self.offset = 0;
            self.partial.clear();
        }
    }

    /// Скармливает новую порцию сырых байт и возвращает все найденные события по порядку.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<ZoneEvent> {
        self.offset = self.offset.saturating_add(bytes.len() as u64);
        let mut events = Vec::new();
        let mut start = 0usize;
        for (i, &b) in bytes.iter().enumerate() {
            if b == b'\n' {
                let slice = &bytes[start..i];
                if self.partial.is_empty() {
                    let s = String::from_utf8_lossy(slice);
                    if let Some(ev) = parse_line(&s, self.game_pid) {
                        events.push(ev);
                    }
                } else {
                    self.partial.extend_from_slice(slice);
                    let s = String::from_utf8_lossy(&self.partial);
                    if let Some(ev) = parse_line(&s, self.game_pid) {
                        events.push(ev);
                    }
                    self.partial.clear();
                }
                start = i + 1;
            }
        }
        if start < bytes.len() {
            self.partial.extend_from_slice(&bytes[start..]);
            // Защита от бесконечно длинной битой строки без `\n`
            if self.partial.len() > 64 * 1024 {
                self.partial.clear();
            }
        }
        events
    }
}

/// Обратный поиск самого свежего события текущего `game_pid` по чанкам (с конца к началу).
/// `read_range(start, len)` должна вернуть прочитанные байты; останавливается на `LOG_OPEN_MARKER`
/// или при достижении лимита `MAX_BACKWARD_SCAN` (8 МБ).
pub fn scan_backward_for_event(
    file_len: u64,
    game_pid: u32,
    mut read_range: impl FnMut(u64, usize) -> Option<Vec<u8>>,
) -> Option<ZoneEvent> {
    let mut end = file_len;
    let mut scanned = 0usize;
    let mut carry_tail = Vec::<u8>::new();

    while end > 0 && scanned < MAX_BACKWARD_SCAN {
        let take = (end.min(BACKWARD_CHUNK as u64) as usize).min(MAX_BACKWARD_SCAN - scanned);
        let start = end - take as u64;
        let mut chunk = read_range(start, take)?;
        scanned += chunk.len();
        chunk.extend_from_slice(&carry_tail);
        carry_tail.clear();

        // Если мы не в самом начале файла, первая строка может быть обрезана — сохраняем её для следующего чанка
        let process_from = if start > 0 {
            if let Some(nl) = chunk.iter().position(|&b| b == b'\n') {
                carry_tail.extend_from_slice(&chunk[..nl + 1]);
                nl + 1
            } else {
                carry_tail = chunk;
                end = start;
                continue;
            }
        } else {
            0
        };

        let text = String::from_utf8_lossy(&chunk[process_from..]);
        for line in text.lines().rev() {
            if line.contains(LOG_OPEN_MARKER) {
                return None;
            }
            if let Some(ev) = parse_line(line, game_pid) {
                return Some(ev);
            }
        }
        end = start;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_poe2_lines_and_blocks_chat_spoof() {
        let pid = 26460;
        let logbook = r#"2026/12/30 21:20:35 17564796 2caa061b [DEBUG Client 26460] Generating level 82 area "ExpeditionLogBook_Tundra" with seed 3299587760"#;
        assert_eq!(
            parse_line(logbook, pid),
            Some(ZoneEvent::Entered(ZoneKey { area_id: "ExpeditionLogBook_Tundra".into(), seed: 3299587760 }))
        );
        assert!(match parse_line(logbook, pid) {
            Some(ZoneEvent::Entered(k)) => k.is_logbook() && !k.is_hideout(),
            _ => false,
        });

        let hideout = r#"2026/12/30 21:19:49 17519421 2caa061b [DEBUG Client 26460] Generating level 65 area "HideoutBird" with seed 1"#;
        assert!(match parse_line(hideout, pid) {
            Some(ZoneEvent::Entered(k)) => k.is_hideout(),
            _ => false,
        });

        let disc = r#"2026/12/30 20:40:43 15173593 2d8e8fbb [INFO Client 26460] Abnormal disconnect: Не удалось подключиться к области."#;
        assert_eq!(parse_line(disc, pid), Some(ZoneEvent::Disconnected));

        // Чужой PID игнорируется
        assert_eq!(parse_line(logbook, 99999), None);

        // Подделка в чате игнорируется!
        let spoof = r#"2026/12/30 21:21:00 17580000 12345678 [INFO Client 26460] #EvilPlayer: [DEBUG Client 26460] Generating level 80 area "MapFake" with seed 42"#;
        assert_eq!(parse_line(spoof, pid), None);
    }

    #[test]
    fn tailer_handles_split_lines_invalid_utf8_and_rotation() {
        let mut t = LogTailer::new(26460, 0);
        let mut part1 = b"2026/12/30 21:00:00 100 abc [INFO Client 26460] chat \xFF\xFE bad\n".to_vec();
        part1.extend_from_slice(b"2026/12/30 21:05:33 16662875 2caa061b [DEBUG Client 26460] Generating level 81 area \"ExpeditionLog");
        assert!(t.feed(&part1).is_empty());

        let part2 = b"Book_Prairie\" with seed 1932513658\n";
        let evs = t.feed(part2);
        assert_eq!(
            evs,
            vec![ZoneEvent::Entered(ZoneKey { area_id: "ExpeditionLogBook_Prairie".into(), seed: 1932513658 })]
        );

        // Ротация файла сбрасывает offset и partial
        let _ = t.feed(b"half line");
        t.sync_file_len(10);
        assert_eq!(t.offset, 0);
        assert!(t.partial.is_empty());
    }

    #[test]
    fn backward_scan_crosses_chunk_boundary_and_stops_at_log_open() {
        let mut buf = Vec::new();
        buf.extend_from_slice(
            b"2026/12/30 20:00:00 100 aa [DEBUG Client 26460] Generating level 81 area \"OldMap\" with seed 111\n",
        );
        buf.extend_from_slice(b"2026/12/30 20:10:00 ***** LOG FILE OPENING *****\n");
        // Шумовые строки > 128 КБ
        let filler = b"2026/12/30 20:11:00 200 bb [INFO Client 26460] noise line padding 0123456789abcdef\n";
        for _ in 0..2200 {
            buf.extend_from_slice(filler);
        }
        let target = b"2026/12/30 20:20:00 300 cc [DEBUG Client 26460] Generating level 82 area \"ExpeditionLogBook_Wastes\" with seed 3689810509\n";
        buf.extend_from_slice(target);
        for _ in 0..2500 {
            buf.extend_from_slice(filler);
        }

        let got = scan_backward_for_event(buf.len() as u64, 26460, |s, l| {
            Some(buf[s as usize..(s as usize + l).min(buf.len())].to_vec())
        });
        assert_eq!(
            got,
            Some(ZoneEvent::Entered(ZoneKey { area_id: "ExpeditionLogBook_Wastes".into(), seed: 3689810509 }))
        );

        // Если после последнего LOG FILE OPENING входа в зону не было — возвращаем None
        let mut buf2 = Vec::new();
        buf2.extend_from_slice(
            b"2026/12/30 20:00:00 100 aa [DEBUG Client 26460] Generating level 81 area \"OldMap\" with seed 111\n",
        );
        buf2.extend_from_slice(b"2026/12/30 20:10:00 ***** LOG FILE OPENING *****\n");
        buf2.extend_from_slice(filler);
        let got2 = scan_backward_for_event(buf2.len() as u64, 26460, |s, l| {
            Some(buf2[s as usize..(s as usize + l).min(buf2.len())].to_vec())
        });
        assert_eq!(got2, None);
    }
}
