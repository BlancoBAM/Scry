pub const XTERM_JS: &str = include_str!("assets/xterm.min.js");
pub const XTERM_CSS: &str = include_str!("assets/xterm.css");
pub const ADDON_FIT_JS: &str = include_str!("assets/addon-fit.min.js");

pub fn login_html(session_name: &str, auth_label: &str, error_msg: Option<&str>) -> String {
    let error_block = if let Some(err) = error_msg {
        format!(r#"<div class="error">{}</div>"#, html_escape(err))
    } else {
        String::new()
    };

    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, maximum-scale=1">
<title>Scry — {session}</title>
<style>
  :root {{
    --bg: #1e1e22;
    --card: #2b2b30;
    --border: #3d3d45;
    --text: #f2f2f5;
    --muted: #a1a1aa;
    --accent: #3584e4;
    --accent-hover: #4a95eb;
    --danger: #e01b24;
  }}
  * {{ box-sizing: border-box; }}
  body {{
    margin: 0;
    min-height: 100vh;
    display: flex;
    align-items: center;
    justify-content: center;
    background: var(--bg);
    color: var(--text);
    font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
    padding: 20px;
  }}
  .card {{
    width: 100%;
    max-width: 380px;
    background: var(--card);
    border: 1px solid var(--border);
    border-radius: 16px;
    padding: 28px 24px;
    box-shadow: 0 12px 32px rgba(0,0,0,0.4);
  }}
  h1 {{ margin: 0 0 6px; font-size: 22px; font-weight: 700; }}
  p.sub {{ margin: 0 0 20px; color: var(--muted); font-size: 14px; }}
  label {{ display: block; font-size: 13px; color: var(--muted); margin-bottom: 6px; }}
  input[type="password"], input[type="text"] {{
    width: 100%;
    padding: 12px 14px;
    border-radius: 10px;
    border: 1px solid var(--border);
    background: #18181b;
    color: var(--text);
    font-size: 16px;
    outline: none;
    margin-bottom: 16px;
  }}
  input:focus {{ border-color: var(--accent); }}
  button {{
    width: 100%;
    padding: 12px;
    border: none;
    border-radius: 10px;
    background: var(--accent);
    color: #fff;
    font-size: 15px;
    font-weight: 600;
    cursor: pointer;
  }}
  button:hover {{ background: var(--accent-hover); }}
  .error {{
    background: rgba(224, 27, 36, 0.16);
    border: 1px solid var(--danger);
    color: #ff9a9e;
    padding: 10px 12px;
    border-radius: 8px;
    font-size: 13px;
    margin-bottom: 16px;
  }}
</style>
</head>
<body>
  <div class="card">
    <h1>Scry Terminal</h1>
    <p class="sub">Session: <strong>{session}</strong></p>
    {error_block}
    <form method="POST" action="/api/login">
      <input type="hidden" name="session" value="{session}">
      <label for="secret">{auth_label}</label>
      <input id="secret" name="secret" type="password" autocomplete="current-password" autofocus required placeholder="Enter {auth_label} or observer code">
      <button type="submit">Connect</button>
    </form>
  </div>
</body>
</html>"#,
        session = html_escape(session_name),
        auth_label = html_escape(auth_label),
        error_block = error_block,
    )
}

pub fn terminal_html(session_name: &str, read_only: bool, observer_token: Option<&str>) -> String {
    let ws_query = if let Some(tok) = observer_token {
        format!("?observer={}", url_encode(tok))
    } else {
        String::new()
    };
    let ro_badge = if read_only {
        r#"<span class="badge ro">View Only</span>"#
    } else {
        r#"<span class="badge rw">Interactive</span>"#
    };
    let mobile_keys = if read_only {
        ""
    } else {
        r#"<div class="toolbar">
      <button onclick="sendKey('\x1b')">Esc</button>
      <button onclick="sendKey('\t')">Tab</button>
      <button id="ctrl-btn" onclick="toggleCtrl()">Ctrl</button>
      <button onclick="sendKey('\x1b[A')">↑</button>
      <button onclick="sendKey('\x1b[B')">↓</button>
      <button onclick="sendKey('\x1b[D')">←</button>
      <button onclick="sendKey('\x1b[C')">→</button>
      <button onclick="sendKey('\x03')">^C</button>
    </div>"#
    };

    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, maximum-scale=1, interactive-widget=resizes-content">
<title>Scry — {session}</title>
<link rel="stylesheet" href="/assets/xterm.css">
<style>
  * {{ box-sizing: border-box; }}
  html, body {{
    margin: 0;
    padding: 0;
    width: 100%;
    height: 100%;
    background: #0f0f12;
    color: #f2f2f5;
    font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }}
  header {{
    height: 40px;
    padding: 0 12px;
    background: #1b1b20;
    border-bottom: 1px solid #2d2d35;
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 13px;
    flex-shrink: 0;
  }}
  .left {{ display: flex; align-items: center; gap: 8px; }}
  .dot {{ width: 9px; height: 9px; border-radius: 50%; background: #f5c211; }}
  .dot.ok {{ background: #33d17a; }}
  .dot.err {{ background: #e01b24; }}
  .badge {{
    font-size: 11px;
    padding: 2px 8px;
    border-radius: 999px;
    font-weight: 600;
  }}
  .badge.rw {{ background: rgba(53, 132, 228, 0.2); color: #78aeed; }}
  .badge.ro {{ background: rgba(245, 194, 17, 0.2); color: #f8e45c; }}
  .logout-btn {{
    background: transparent;
    border: 1px solid #3d3d45;
    color: #c0bfbc;
    padding: 4px 10px;
    border-radius: 6px;
    font-size: 12px;
    cursor: pointer;
  }}
  #terminal-wrap {{
    flex: 1;
    width: 100%;
    padding: 4px;
    overflow: hidden;
  }}
  .toolbar {{
    display: flex;
    gap: 6px;
    padding: 6px 8px;
    background: #1b1b20;
    border-top: 1px solid #2d2d35;
    overflow-x: auto;
    flex-shrink: 0;
  }}
  .toolbar button {{
    background: #2b2b33;
    border: 1px solid #3d3d45;
    color: #f2f2f5;
    border-radius: 6px;
    padding: 6px 12px;
    font-size: 13px;
    font-family: monospace;
    cursor: pointer;
    flex-shrink: 0;
  }}
  .toolbar button.active {{
    background: #3584e4;
    border-color: #3584e4;
  }}
</style>
</head>
<body>
  <header>
    <div class="left">
      <span id="status-dot" class="dot"></span>
      <strong>{session}</strong>
      {ro_badge}
      <span id="status-text" style="color:#9a9996">Connecting...</span>
    </div>
    <form method="POST" action="/api/logout" style="margin:0">
      <button type="submit" class="logout-btn">Disconnect</button>
    </form>
  </header>
  <div id="terminal-wrap"></div>
  {mobile_keys}
  <script src="/assets/xterm.min.js"></script>
  <script src="/assets/addon-fit.min.js"></script>
  <script>
    const readOnly = {read_only};
    const term = new Terminal({{
      cursorBlink: !readOnly,
      disableStdin: readOnly,
      fontSize: 14,
      fontFamily: 'ui-monospace, "Cascadia Code", "JetBrains Mono", Menlo, monospace',
      theme: {{ background: '#0f0f12', foreground: '#f2f2f5' }},
      scrollback: 5000
    }});
    const fitAddon = new FitAddon.FitAddon();
    term.loadAddon(fitAddon);
    term.open(document.getElementById('terminal-wrap'));
    fitAddon.fit();

    let ctrlActive = false;
    function toggleCtrl() {{
      ctrlActive = !ctrlActive;
      const btn = document.getElementById('ctrl-btn');
      if (btn) btn.classList.toggle('active', ctrlActive);
    }}

    let ws = null;
    let reconnectDelay = 1000;
    const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
    const wsUrl = `${{proto}}//${{location.host}}/ws/{session_url}{ws_query}`;

    function setStatus(cls, text) {{
      const dot = document.getElementById('status-dot');
      const lbl = document.getElementById('status-text');
      dot.className = 'dot ' + cls;
      lbl.textContent = text;
    }}

    function sendResize() {{
      if (ws && ws.readyState === WebSocket.OPEN) {{
        ws.send(JSON.stringify({{ type: 'resize', cols: term.cols, rows: term.rows }}));
      }}
    }}

    function sendKey(seq) {{
      if (readOnly || !ws || ws.readyState !== WebSocket.OPEN) return;
      ws.send(new TextEncoder().encode(seq));
      term.focus();
    }}

    function connect() {{
      setStatus('', 'Connecting...');
      ws = new WebSocket(wsUrl);
      ws.binaryType = 'arraybuffer';
      ws.onopen = () => {{
        reconnectDelay = 1000;
        setStatus('ok', 'Connected');
        fitAddon.fit();
        sendResize();
        term.focus();
      }};
      ws.onmessage = (ev) => {{
        if (ev.data instanceof ArrayBuffer) {{
          term.write(new Uint8Array(ev.data));
        }} else {{
          term.write(ev.data);
        }}
      }};
      ws.onclose = (ev) => {{
        if (ev.code === 4401 || ev.code === 4403) {{
          setStatus('err', 'Access revoked');
          return;
        }}
        setStatus('err', 'Reconnecting...');
        setTimeout(connect, reconnectDelay);
        reconnectDelay = Math.min(reconnectDelay * 1.5, 10000);
      }};
    }}

    term.onData((data) => {{
      if (readOnly || !ws || ws.readyState !== WebSocket.OPEN) return;
      if (ctrlActive && data.length === 1) {{
        const code = data.toUpperCase().charCodeAt(0);
        if (code >= 64 && code <= 95) {{
          data = String.fromCharCode(code - 64);
        }}
        toggleCtrl();
      }}
      ws.send(new TextEncoder().encode(data));
    }});

    window.addEventListener('resize', () => {{
      fitAddon.fit();
      sendResize();
    }});

    connect();
  </script>
</body>
</html>"#,
        session = html_escape(session_name),
        session_url = url_encode(session_name),
        ro_badge = ro_badge,
        mobile_keys = mobile_keys,
        read_only = read_only,
        ws_query = ws_query,
    )
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.' {
                (b as char).to_string()
            } else {
                format!("%{:02X}", b)
            }
        })
        .collect()
}
