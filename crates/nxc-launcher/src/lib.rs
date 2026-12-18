//! Помощники лаунчера: связь с программой в режиме `--app` и чтение её ответов (docs/APP.md, J-051).

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

/// Значение поля `key` из ответа-строки JSON (плоский объект; в списке — первое вхождение).
/// Строка возвращается без кавычек и с раскрытыми `\"`, `\\`, `\n`; число и `true/false` — как есть.
pub fn field(json: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\":");
    let start = json.find(&pat)? + pat.len();
    let rest = &json[start..];
    if let Some(body) = rest.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = body.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => return Some(out),
                '\\' => match chars.next()? {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    'u' => {
                        let code: String = chars.by_ref().take(4).collect();
                        out.extend(u32::from_str_radix(&code, 16).ok().and_then(char::from_u32));
                    }
                    c => out.push(c),
                },
                c => out.push(c),
            }
        }
        None
    } else {
        let end = rest.find([',', '}', ']']).unwrap_or(rest.len());
        Some(rest[..end].trim().to_string())
    }
}

/// Элементы списка `key` (`[{…},{…}]`) — каждый строкой, чтобы читать их через `field`.
pub fn items(json: &str, key: &str) -> Vec<String> {
    let pat = format!("\"{key}\":[");
    let Some(start) = json.find(&pat) else { return vec![] };
    let rest = &json[start + pat.len()..];
    let (mut depth, mut from, mut out) = (0usize, 0usize, Vec::new());
    for (i, c) in rest.char_indices() {
        match c {
            '{' => {
                if depth == 0 {
                    from = i;
                }
                depth += 1;
            }
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    out.push(rest[from..=i].to_string());
                }
            }
            ']' if depth == 0 => break,
            _ => {}
        }
    }
    out
}

/// Ответ программы.
pub struct Resp(pub String);

impl Resp {
    pub fn ok(&self) -> bool {
        field(&self.0, "ok").as_deref() == Some("true")
    }
    pub fn get(&self, key: &str) -> String {
        field(&self.0, key).unwrap_or_default()
    }
    /// Текст ошибки для человека.
    pub fn text(&self) -> String {
        let t = self.get("text");
        if t.is_empty() { self.0.clone() } else { t }
    }
}

/// Запущенная программа ядра в режиме `--app`.
pub struct App {
    pub name: String,
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl App {
    /// Запустить и дождаться строки готовности. Журнал программы — в файл `log`.
    pub fn start(exe: &std::path::Path, args: &[String], log: &std::path::Path) -> Result<Self, String> {
        let name = exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let err = std::fs::File::create(log).map_err(|e| format!("журнал {}: {e}", log.display()))?;
        let mut child = Command::new(exe)
            .args(args)
            .arg("--app")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(err)
            .spawn()
            .map_err(|e| format!("не запустить {}: {e}", exe.display()))?;
        let input = child.stdin.take().ok_or("нет ввода")?;
        let output = BufReader::new(child.stdout.take().ok_or("нет вывода")?);
        let mut app = Self { name, child, input, output };
        let first = app.read().map_err(|e| format!("{} не запустился: {e}; журнал {}", app.name, log.display()))?;
        if !first.ok() {
            return Err(format!("{}: {}", app.name, first.text()));
        }
        Ok(app)
    }

    fn read(&mut self) -> Result<Resp, String> {
        loop {
            let mut line = String::new();
            if self.output.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
                return Err("программа закрылась".into());
            }
            if line.starts_with('{') {
                return Ok(Resp(line.trim().to_string()));
            }
        }
    }

    /// Команда и ответ. Если программа упала — ответ с ошибкой, а не паника.
    pub fn call(&mut self, cmd: &str) -> Resp {
        if let Err(e) = writeln!(self.input, "{cmd}").and_then(|()| self.input.flush()) {
            return Resp(format!("{{\"ok\":false,\"error\":\"dead\",\"text\":\"{} не отвечает: {e}\"}}", self.name));
        }
        self.read().unwrap_or_else(|e| Resp(format!("{{\"ok\":false,\"error\":\"dead\",\"text\":\"{}: {e}\"}}", self.name)))
    }

    /// Закрыть: команда (`quit` или `stop`), потом ждать до 10 с, потом силой.
    pub fn close(mut self, cmd: &str) {
        let _ = writeln!(self.input, "{cmd}");
        let _ = self.input.flush();
        for _ in 0..100 {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_fields_and_lists() {
        let j = r#"{"id":2,"ok":true,"balance":5,"balance_nxc":"5 963.1","t":"a\"b\nc","peers":[{"addr":"1.2.3.4:9","height":7},{"addr":"x","height":8}]}"#;
        assert_eq!(field(j, "ok").as_deref(), Some("true"));
        assert_eq!(field(j, "balance").as_deref(), Some("5"));
        assert_eq!(field(j, "balance_nxc").as_deref(), Some("5 963.1"));
        assert_eq!(field(j, "t").as_deref(), Some("a\"b\nc"));
        assert_eq!(field(j, "nope"), None);
        let p = items(j, "peers");
        assert_eq!(p.len(), 2);
        assert_eq!(field(&p[1], "height").as_deref(), Some("8"));
        assert!(items(r#"{"peers":[]}"#, "peers").is_empty());
    }
}
