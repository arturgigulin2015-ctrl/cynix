//! Язык команд «окно → программа» (режим `--app`, J-049, J-050; docs/APP.md).
//!
//! Команда — одна строка текста: `[#id] слово параметры…`, например `#7 send M1QX… 5`.
//! Так её удобно набрать руками в терминале и так же просто послать из окна.
//! Ответ — одна строка JSON: `{"id":7,"ok":true,"tx":"…"}` или
//! `{"id":7,"ok":false,"error":"код","text":"для человека"}`.
//! Журнал программы в режиме `--app` идёт в stderr, в stdout — только ответы.
//! Внешних библиотек нет: разбор — по пробелам, JSON только пишется.

use std::fmt::Write as _;
use std::io::{BufRead, Write};

/// Версия языка команд; окно не работает с программой другой версии.
pub const API: u64 = 1;

/// Разобранная команда.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub id: Option<u64>,
    pub cmd: String,
    pub args: Vec<String>,
}

impl Request {
    /// Пустая строка или комментарий `//` — `None`.
    pub fn parse(line: &str) -> Option<Self> {
        let line = line.trim();
        if line.is_empty() || line.starts_with("//") {
            return None;
        }
        let mut words = line.split_whitespace();
        let mut first = words.next()?;
        let mut id = None;
        if let Some(n) = first.strip_prefix('#') {
            id = n.parse().ok();
            first = words.next().unwrap_or("");
        }
        Some(Self { id, cmd: first.to_lowercase().replace('-', "_"), args: words.map(String::from).collect() })
    }

    pub fn arg(&self, i: usize) -> Option<&str> {
        self.args.get(i).map(String::as_str)
    }

    /// Параметр номер `i` обязателен.
    pub fn need(&self, i: usize, what: &str) -> Result<&str, Reply> {
        self.arg(i).ok_or_else(|| Reply::err("missing_arg", &format!("нужен параметр: {what}")))
    }

    /// Всё с параметра `i` до конца строки через пробел (пароль, слова).
    pub fn rest(&self, i: usize) -> String {
        self.args.get(i..).map(|a| a.join(" ")).unwrap_or_default()
    }
}

/// Ответ: поля по порядку, значения уже в виде JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    fields: Vec<(String, String)>,
}

/// Байты в шестнадцатеричном виде (хеши в ответах).
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// Строка в кавычках JSON.
pub fn json_str(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

impl Reply {
    pub fn ok() -> Self {
        Self { fields: vec![("ok".into(), "true".into())] }
    }

    /// Ошибка: `code` — для программы окна, `text` — для человека.
    pub fn err(code: &str, text: &str) -> Self {
        Self::raw_fields(vec![("ok".into(), "false".into()), ("error".into(), json_str(code)), ("text".into(), json_str(text))])
    }

    fn raw_fields(fields: Vec<(String, String)>) -> Self {
        Self { fields }
    }

    pub fn is_ok(&self) -> bool {
        self.fields.first().is_some_and(|(_, v)| v == "true")
    }

    pub fn str(mut self, k: &str, v: &str) -> Self {
        self.fields.push((k.into(), json_str(v)));
        self
    }

    /// Число. Суммы в атомах тоже числом — `u64` целый, без дробей.
    pub fn num(mut self, k: &str, v: impl Into<u128>) -> Self {
        self.fields.push((k.into(), v.into().to_string()));
        self
    }

    pub fn bool(mut self, k: &str, v: bool) -> Self {
        self.fields.push((k.into(), v.to_string()));
        self
    }

    /// Готовый JSON (список, вложенный объект).
    pub fn raw(mut self, k: &str, json: String) -> Self {
        self.fields.push((k.into(), json));
        self
    }

    /// Вложенный объект для списков: `{"k":v,…}` без `ok`.
    pub fn object(&self) -> String {
        let body: Vec<String> = self.fields.iter().skip(1).map(|(k, v)| format!("{}:{v}", json_str(k))).collect();
        format!("{{{}}}", body.join(","))
    }

    pub fn line(&self, id: Option<u64>) -> String {
        let mut parts = Vec::with_capacity(self.fields.len() + 1);
        if let Some(id) = id {
            parts.push(format!("\"id\":{id}"));
        }
        parts.extend(self.fields.iter().map(|(k, v)| format!("{}:{v}", json_str(k))));
        format!("{{{}}}", parts.join(","))
    }
}

/// Цикл режима `--app`: читать команды из `input`, ответы — в `out`.
/// Общие команды `version` и `help` отвечаются здесь; `quit` — выход из цикла.
/// `handler` возвращает `None` на неизвестную команду.
pub fn serve(program: &str, commands: &[&str], input: impl BufRead, mut out: impl Write, mut handler: impl FnMut(&Request) -> Option<Reply>) {
    let _ = writeln!(out, "{}", Reply::ok().str("program", program).num("api", API).str("version", env!("CARGO_PKG_VERSION")).num("protocol", u64::from(crate::proto::PROTOCOL)).str("event", "ready").line(None));
    let _ = out.flush();
    for line in input.lines() {
        let Ok(line) = line else { break };
        let Some(r) = Request::parse(&line) else { continue };
        let reply = match r.cmd.as_str() {
            "version" => Reply::ok().str("program", program).num("api", API).str("version", env!("CARGO_PKG_VERSION")),
            "help" => Reply::ok().raw("commands", format!("[{}]", commands.iter().map(|c| json_str(c)).collect::<Vec<_>>().join(","))),
            "quit" | "exit" => {
                let _ = writeln!(out, "{}", Reply::ok().line(r.id));
                let _ = out.flush();
                return;
            }
            _ => handler(&r).unwrap_or_else(|| Reply::err("unknown_cmd", &format!("нет команды {}; список — help", r.cmd))),
        };
        let _ = writeln!(out, "{}", reply.line(r.id));
        let _ = out.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_id_cmd_args() {
        let r = Request::parse("  #7 Send M1QX  5 ").unwrap();
        assert_eq!(r, Request { id: Some(7), cmd: "send".into(), args: vec!["M1QX".into(), "5".into()] });
        assert_eq!(Request::parse("node-status").unwrap().cmd, "node_status");
        assert_eq!(Request::parse("   "), None);
        assert_eq!(Request::parse("// заметка"), None);
        assert_eq!(Request::parse("unlock мой пароль").unwrap().rest(0), "мой пароль");
    }

    #[test]
    fn reply_is_json_with_escapes() {
        assert_eq!(Reply::ok().num("height", 5u64).str("t", "a\"b\n").line(Some(3)), r#"{"id":3,"ok":true,"height":5,"t":"a\"b\n"}"#);
        let e = Reply::err("not_enough_funds", "мало");
        assert!(!e.is_ok());
        assert_eq!(e.line(None), r#"{"ok":false,"error":"not_enough_funds","text":"мало"}"#);
        assert_eq!(Reply::ok().num("a", 1u64).object(), r#"{"a":1}"#);
    }

    #[test]
    fn serve_answers_and_unknown_does_not_stop() {
        let input = b"#1 version\n#2 nothing\n#3 ping\nquit\n#4 ping\n";
        let mut out = Vec::new();
        serve("t", &["ping"], &input[..], &mut out, |r| (r.cmd == "ping").then(|| Reply::ok().str("pong", "yes")));
        let s = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = s.lines().collect();
        assert_eq!(lines.len(), 5, "{s}");
        assert!(lines[0].contains("\"event\":\"ready\""));
        assert!(lines[1].starts_with("{\"id\":1,\"ok\":true,\"program\":\"t\",\"api\":1"));
        assert!(lines[2].contains("unknown_cmd"));
        assert_eq!(lines[3], r#"{"id":3,"ok":true,"pong":"yes"}"#);
        assert_eq!(lines[4], r#"{"ok":true}"#, "после quit команды не читаются");
    }
}
