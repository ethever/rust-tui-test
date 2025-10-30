use std::{
    io::{Write, stdout},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use crossterm::{
    ExecutableCommand,
    cursor::MoveTo,
    event::{self, Event, KeyCode},
    terminal::{self, size},
};

/// 开启 LNM（Linefeed New Line Mode）：把 `\n` 当作 `\r\n` 处理，避免新行继承列位置导致“斜着走”
fn enable_lnm(out: &mut impl Write) {
    // ESC [ 20 h
    write!(out, "\x1b[20h").ok();
    out.flush().ok();
}

/// 关闭 LNM
fn disable_lnm(out: &mut impl Write) {
    // ESC [ 20 l
    write!(out, "\x1b[20l").ok();
    out.flush().ok();
}

/// 设置滚动区域：1-based，包含 top/bottom
fn set_scroll_region(top: u16, bottom: u16, out: &mut impl Write) {
    write!(out, "\x1b[{};{}r", top, bottom).ok(); // CSI <top>;<bottom> r
    out.flush().ok();
}

/// 恢复滚动区域为整屏
fn reset_scroll_region(out: &mut impl Write) {
    write!(out, "\x1b[r").ok(); // CSI r
    out.flush().ok();
}

/// 清整行
fn clear_line(out: &mut impl Write) {
    write!(out, "\x1b[2K").ok(); // CSI 2K
}

/// 画底部状态行，并把光标复位到“日志区最后一行的列 0”
fn draw_status_and_restore_cursor(
    out: &Arc<Mutex<std::io::Stdout>>,
    text: &str,
    cols: u16,
    rows: u16,
) {
    let mut guard = out.lock().unwrap();

    // 1) 底行
    guard.execute(MoveTo(0, rows.saturating_sub(1))).ok();
    clear_line(&mut *guard);

    // 裁剪/填充（这里仅裁剪，避免残留）
    let mut s = text.to_string();
    if s.len() > cols as usize {
        s.truncate(cols as usize);
    }
    write!(&mut *guard, "{}", s).ok();
    guard.flush().ok();

    // 2) 回到日志区最后一行列 0，确保 println! 落在滚动区
    if rows >= 2 {
        guard.execute(MoveTo(0, rows - 2)).ok();
        guard.flush().ok();
    }
}

fn main() -> eyre::Result<()> {
    // 原始模式以便可靠捕获事件；不进入备用屏幕，保留历史缓冲
    terminal::enable_raw_mode()?;
    let out = Arc::new(Mutex::new(stdout()));

    // 初始尺寸 & 终端模式设置
    let (mut cols, mut rows) = size()?;
    {
        let mut guard = out.lock().unwrap();
        enable_lnm(&mut *guard); // 开启 LNM（关键）
        if rows >= 2 {
            set_scroll_region(1, rows - 1, &mut *guard);
            guard.execute(MoveTo(0, rows - 2)).ok(); // 日志区最后一行列 0
            guard.flush().ok();
        }
    }

    // 日志线程：普通 writeln!/println! 即可（通过 Mutex 串行化，避免和状态输出交错）
    let out_log = Arc::clone(&out);
    let start = Instant::now();
    let _log_thread = thread::spawn(move || {
        let mut i: u64 = 0;
        loop {
            {
                let mut guard = out_log.lock().unwrap();
                // 在 LNM 模式下，仅使用 `writeln!`（等价 println!）即可，\n 会自动变成 \r\n
                writeln!(
                    &mut *guard,
                    "log line #{i:<5} | elapsed={:?}",
                    start.elapsed()
                )
                .ok();
                guard.flush().ok();
            }
            i += 1;
            thread::sleep(Duration::from_millis(80));
        }
    });

    // 主循环：事件处理 & 刷新状态栏
    loop {
        if event::poll(Duration::from_millis(100))? {
            match event::read()? {
                Event::Key(k) if k.code == KeyCode::Char('q') => break,
                Event::Resize(w, h) => {
                    // 先恢复再设置，避免错行
                    let mut guard = out.lock().unwrap();
                    reset_scroll_region(&mut *guard);
                    cols = w;
                    rows = h;
                    if rows >= 2 {
                        set_scroll_region(1, rows - 1, &mut *guard);
                        guard.execute(MoveTo(0, rows - 2)).ok();
                        guard.flush().ok();
                    }
                }
                _ => {}
            }
        }

        // 刷新底部状态：可放表头/指标
        let uptime = Instant::now().duration_since(start);
        let status = format!(
            "HEADER | CPU usr sys idl | MEM used/free | IO r/w | NET recv/send | Uptime {:?}  —  press 'q' to quit",
            uptime
        );
        draw_status_and_restore_cursor(&out, &status, cols, rows);
    }

    // ——干净退出——
    {
        let mut guard = out.lock().unwrap();
        reset_scroll_region(&mut *guard);
        // 清掉底行并把光标留在历史底部后再退出 raw 模式
        guard.execute(MoveTo(0, rows.saturating_sub(1))).ok();
        clear_line(&mut *guard);
        guard.execute(MoveTo(0, rows.saturating_sub(1))).ok();
        writeln!(&mut *guard).ok(); // 推一行，避免“混在一起”
        disable_lnm(&mut *guard); // 关闭 LNM（关键）
        guard.flush().ok();
    }
    terminal::disable_raw_mode()?;

    Ok(())
}
