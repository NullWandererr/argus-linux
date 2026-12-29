use super::{
    desktop::{Desktop, amount, panel, rate},
    performance::{Meter, plot},
};
use crate::product_theme::token;
use argus_core::{Snapshot, i18n::text, tr};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    fs::{self, OpenOptions},
    io::{self, BufRead, Write},
    os::unix::fs::{FileExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

const HOUR: i64 = 3_600_000;
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Sample {
    at: i64,
    levels: [Option<f64>; 5],
    memory: u64,
    top: Vec<(String, u32, f32, u64)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    watch: Option<Observation>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Observation {
    key: String,
    name: String,
    pid: u32,
    cpu: f32,
    memory: u64,
}

impl Sample {
    pub fn from_snapshot(s: &Snapshot) -> Self {
        let mut rows: Vec<_> = s.processes.iter().collect();
        rows.sort_unstable_by(|a, b| {
            b.cpu
                .total_cmp(&a.cpu)
                .then(b.working_set.cmp(&a.working_set))
                .then(a.pid.cmp(&b.pid))
        });
        Self {
            watch: None,
            at: s.timestamp,
            levels: Meter::ALL.map(|m| m.level(s)),
            memory: s.system.mem_used,
            top: rows
                .into_iter()
                .take(12)
                .map(|p| (p.name.to_string(), p.pid, p.cpu, p.working_set))
                .collect(),
        }
    }
}

fn state_dir() -> io::Result<PathBuf> {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/state")))
        .map(|p| p.join("argus-linux/history"))
        .ok_or(io::ErrorKind::NotFound.into())
}
pub(super) fn restore(now: i64) -> VecDeque<Sample> {
    state_dir()
        .map(|dir| restore_from(&dir, now))
        .unwrap_or_default()
}
fn restore_from(dir: &Path, now: i64) -> VecDeque<Sample> {
    let mut samples = Vec::new();
    for bucket in [now / HOUR - 1, now / HOUR] {
        if let Ok(file) = fs::File::open(dir.join(format!("{bucket}.jsonl"))) {
            // Lines are split as bytes: an interrupted write can cut a UTF-8
            // sequence, and only that line may be lost, not the ones after it.
            for line in io::BufReader::new(file).split(b'\n').map_while(Result::ok) {
                if let Ok(s) = serde_json::from_slice::<Sample>(&line) {
                    if (now - HOUR..=now).contains(&s.at) {
                        samples.push(s);
                    }
                }
            }
        }
    }
    samples.sort_by_key(|s| s.at);
    samples.dedup_by_key(|s| s.at / 5000);
    samples.into()
}
/// Opens an hour file for appending. If a previous writer stopped in the middle
/// of a line, that line is closed first so the next sample starts on its own.
fn open_bucket(path: &Path) -> io::Result<fs::File> {
    let mut file = OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .mode(0o600)
        .open(path)?;
    let len = file.metadata()?.len();
    if len > 0 {
        let mut last = [0];
        file.read_exact_at(&mut last, len - 1)?;
        if last[0] != b'\n' {
            file.write_all(b"\n")?;
        }
    }
    Ok(file)
}
enum HistoryWrite {
    Record(Sample),
    Rewind(i64),
}

fn rewind_on_disk(dir: &Path, now: i64) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "jsonl") {
            continue;
        }
        let Some(hour) = path
            .file_stem()
            .and_then(|s| s.to_str()?.parse::<i64>().ok())
        else {
            continue;
        };
        if hour > now / HOUR {
            fs::remove_file(path)?;
        } else if hour == now / HOUR {
            let bytes = fs::read(&path)?;
            let kept: Vec<u8> = bytes
                .split_inclusive(|&byte| byte == b'\n')
                .filter(|line| serde_json::from_slice::<Sample>(line).map_or(true, |s| s.at <= now))
                .flatten()
                .copied()
                .collect();
            if kept.len() != bytes.len() {
                super::inventory::atomic_write(&path, &kept)?;
            }
        }
    }
    Ok(())
}

fn store_in(
    dir: &Path,
    started_at: i64,
    samples: smol::channel::Receiver<HistoryWrite>,
) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .mode(0o600)
        .write(true)
        .open(dir.join("writer.lock"))?;
    if lock.try_lock().is_err() {
        return Ok(());
    }
    // The clock may also have been adjusted while Argus was closed.
    rewind_on_disk(dir, started_at)?;
    let mut bucket = -1;
    let mut output = None;
    while let Ok(event) = samples.recv_blocking() {
        let s = match event {
            HistoryWrite::Record(sample) => sample,
            HistoryWrite::Rewind(now) => {
                output = None;
                bucket = -1;
                rewind_on_disk(dir, now)?;
                continue;
            }
        };
        let next = s.at / HOUR;
        if next != bucket {
            for entry in fs::read_dir(dir)?.flatten() {
                let path = entry.path();
                if entry.file_type().is_ok_and(|t| t.is_file())
                    && path.extension().is_some_and(|x| x == "jsonl")
                    && path
                        .file_stem()
                        .and_then(|v| v.to_str())
                        .and_then(|v| v.parse::<i64>().ok())
                        .is_some_and(|n| n < next - 1)
                {
                    fs::remove_file(path)?;
                }
            }
            output = Some(open_bucket(&dir.join(format!("{next}.jsonl")))?);
            bucket = next;
        }
        if let Some(file) = output.as_mut() {
            let mut line = serde_json::to_vec(&s)?;
            line.push(b'\n');
            file.write_all(&line)?;
        }
    }
    Ok(())
}
pub(super) struct Timeline {
    samples: VecDeque<Sample>,
    pub metric: Meter,
    span: i64,
    cursor: Option<i64>,
    sender: Option<smol::channel::Sender<HistoryWrite>>,
    pending_rewind: Option<i64>,
    pub watching: Option<String>,
    pub watch_page: bool,
}
impl Timeline {
    pub fn new(samples: VecDeque<Sample>, started_at: Option<i64>) -> Self {
        let sender = started_at.map(|at| {
            let (tx, rx) = smol::channel::bounded(12);
            std::thread::spawn(move || {
                if let Ok(dir) = state_dir() {
                    let _ = store_in(&dir, at, rx);
                }
            });
            tx
        });
        Self {
            watching: None,
            watch_page: false,
            samples,
            metric: Meter::Cpu,
            span: 300_000,
            cursor: None,
            sender,
            pending_rewind: None,
        }
    }
    /// The sample the page presents: the chosen moment, or the latest one live.
    fn shown(&self) -> Option<&Sample> {
        match self.cursor {
            Some(at) => self
                .samples
                .binary_search_by_key(&at, |s| s.at)
                .ok()
                .map(|i| &self.samples[i]),
            None => self.samples.back(),
        }
    }
    pub fn push(&mut self, s: &Snapshot, enabled: bool) {
        let now = s.timestamp;
        // Samples stay sorted by time, so pruning only touches the ends: the
        // front holds those older than an hour and, after the clock moves
        // back, the back holds those that now lie in the future.
        while self.samples.front().is_some_and(|p| p.at < now - HOUR) {
            self.samples.pop_front();
        }
        while self.samples.back().is_some_and(|p| p.at > now) {
            self.samples.pop_back();
            self.pending_rewind = Some(self.pending_rewind.map_or(now, |at| at.min(now)));
        }
        // Keep the rewind ahead of later writes even if the bounded queue was full.
        if let (Some(tx), Some(at)) = (&self.sender, self.pending_rewind)
            && tx.try_send(HistoryWrite::Rewind(at)).is_ok()
        {
            self.pending_rewind = None;
        }
        if self
            .cursor
            .is_some_and(|at| self.samples.binary_search_by_key(&at, |p| p.at).is_err())
        {
            // The chosen moment left the buffer: go back to live data, visibly,
            // instead of showing current processes under that moment's label.
            self.cursor = None;
        }
        if !enabled
            || s.seq < 2
            || self
                .samples
                .back()
                .is_some_and(|p| p.at / 5000 == s.timestamp / 5000)
        {
            return;
        }
        let mut sample = Sample::from_snapshot(s);
        if let Some(key) = self.watching.as_deref() {
            if let Some(p) = s
                .processes
                .iter()
                .find(|p| p.instance_key.as_deref() == Some(key))
            {
                sample.watch = Some(Observation {
                    key: key.into(),
                    name: p.name.to_string(),
                    pid: p.pid,
                    cpu: p.cpu,
                    memory: p.working_set,
                });
            } else {
                self.watching = None;
            }
        }
        if let Some(tx) = &self.sender
            && self.pending_rewind.is_none()
        {
            let _ = tx.try_send(HistoryWrite::Record(sample.clone()));
        }
        self.samples.push_back(sample);
    }
}
fn clock(ms: i64) -> String {
    time::OffsetDateTime::from_unix_timestamp(ms / 1000)
        .ok()
        .map(|t| {
            let t =
                t.to_offset(time::UtcOffset::local_offset_at(t).unwrap_or(time::UtcOffset::UTC));
            format!("{:02}:{:02}:{:02}", t.hour(), t.minute(), t.second())
        })
        .unwrap_or_default()
}
impl Desktop {
    pub(super) fn history_tools(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut bar = div().flex().gap_1().items_center();
        for (i, (watch, key)) in [
            (false, "history.page.system"),
            (true, "history.watch.title"),
        ]
        .into_iter()
        .enumerate()
        {
            bar = bar.child(
                div()
                    .id(("history-view", i))
                    .px_2()
                    .py_1()
                    .cursor_pointer()
                    .rounded_md()
                    .when(self.timeline.watch_page == watch, |d| {
                        d.bg(token("control-checked", self.dark))
                    })
                    .child(text(key))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.timeline.watch_page = watch;
                        cx.notify();
                    })),
            );
        }
        bar
    }
    pub(super) fn watch_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let h = &self.timeline;
        let dark = self.dark;
        let mut list = panel(dark)
            .id("watch-records")
            .size_full()
            .overflow_y_scroll()
            .p_4()
            .gap_2();
        let mut header = div()
            .flex()
            .items_center()
            .gap_3()
            .child(div().text_lg().child(text("history.watch.title")))
            .child(div().flex_1());
        if h.watching.is_some() {
            header = header.child(
                div()
                    .id("stop-watch")
                    .cursor_pointer()
                    .child(text("history.watch.stop"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.timeline.watching = None;
                        cx.notify();
                    })),
            );
        }
        list = list.child(header);
        if h.samples.iter().any(|s| s.watch.is_some()) {
            list = list.child(history_row(
                [
                    text("history.watch.column.last"),
                    text("common.name"),
                    Meter::Cpu.label(),
                    Meter::Memory.label(),
                ],
                dark,
                true,
            ));
            for (s, w) in h
                .samples
                .iter()
                .rev()
                .filter_map(|s| Some((s, s.watch.as_ref()?)))
                .take(720)
            {
                list = list.child(history_row(
                    [
                        clock(s.at),
                        format!("{} · {}", w.name, w.pid),
                        format!("{:.1} %", w.cpu),
                        amount(w.memory),
                    ],
                    dark,
                    false,
                ));
            }
        } else {
            list = list.child(text(if h.watching.is_some() {
                "history.watch.state.recording"
            } else {
                "history.watch.empty"
            }));
        }
        list.child(
            div()
                .id("choose-watch")
                .cursor_pointer()
                .text_color(token("accent", dark))
                .child(text("history.watch.openProcesses"))
                .on_click(cx.listener(|this, _, w, cx| {
                    this.navigate(argus_view_logic::page::Page::Processes, w, cx)
                })),
        )
    }
    pub(super) fn history_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let h = &self.timeline;
        let dark = self.dark;
        let end = h.samples.back().map_or(self.snapshot.timestamp, |s| s.at);
        let start = end - h.span;
        let active = h.shown();
        let metric = h.metric;
        let mut series = Vec::new();
        let mut prev = None;
        for s in h.samples.iter().filter(|s| s.at >= start) {
            let x = (s.at - start) as f32 / h.span as f32;
            if prev.is_some_and(|p| s.at - p > 15_000) {
                series.push((x, None));
            }
            series.push((x, s.levels[metric as usize]));
            prev = Some(s.at);
        }
        let max = if metric.percent_axis() {
            100.
        } else {
            series.iter().filter_map(|v| v.1).fold(1., f64::max)
        };
        let mut metrics = div().flex().gap_1().items_center().h_9();
        for (i, m) in Meter::ALL.into_iter().enumerate() {
            let value = active
                .and_then(|s| {
                    s.levels[i].map(|v| {
                        if m == Meter::Memory {
                            amount(s.memory)
                        } else if m.percent_axis() {
                            format!("{v:.1} %")
                        } else {
                            rate(v as u64)
                        }
                    })
                })
                .unwrap_or_else(|| "—".into());
            metrics = metrics.child(
                div()
                    .id(("history-meter", i))
                    .px_3()
                    .py_1()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded_md()
                    .cursor_pointer()
                    .when(m == metric, |d| d.bg(token("control-checked", dark)))
                    .child(div().size(px(7.)).bg(m.color(dark)).rounded_sm())
                    .child(m.label())
                    .child(value)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.timeline.metric = m;
                        cx.notify();
                    })),
            );
        }
        let mut points = div().absolute().inset_0().flex();
        for i in 0..60usize {
            points = points.child(
                div()
                    .id(("history-moment", i))
                    .h_full()
                    .flex_1()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let t = start + ((i as i64 * 2 + 1) * this.timeline.span) / 120;
                        this.timeline.cursor = this
                            .timeline
                            .samples
                            .iter()
                            .filter(|s| s.at >= start)
                            .min_by_key(|s| (s.at - t).abs())
                            .map(|s| s.at);
                        cx.notify();
                    })),
            );
        }
        let mut ranges = div()
            .flex()
            .items_center()
            .gap_3()
            .h_8()
            .child(clock(start));
        for (i, (ms, label)) in [(300_000, "history.range.5m"), (HOUR, "history.range.1h")]
            .into_iter()
            .enumerate()
        {
            ranges = ranges.child(
                div()
                    .id(("time-range", i))
                    .cursor_pointer()
                    .rounded_md()
                    .px_2()
                    .when(ms == h.span, |d| d.bg(token("control-checked", dark)))
                    .child(text(label))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.timeline.span = ms;
                        this.timeline.cursor = None;
                        cx.notify();
                    })),
            );
        }
        ranges = ranges.child(div().flex_1()).child(clock(end)).child(
            div()
                .id("live")
                .cursor_pointer()
                .px_2()
                .rounded_md()
                .when(h.cursor.is_none(), |d| d.bg(token("control-checked", dark)))
                .child(text("history.live.on"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.timeline.cursor = None;
                    cx.notify();
                })),
        );
        let mut table = panel(dark)
            .id("history-top")
            .overflow_y_scroll()
            .flex_1()
            .min_h_0()
            .p_3()
            .gap_1();
        if let Some(s) = active {
            let fmt = if h.cursor.is_none() {
                tr!("history.table.latest", time = clock(s.at))
            } else {
                tr!("history.table.moment", time = clock(s.at))
            };
            table = table
                .child(div().text_base().mb_2().child(fmt))
                .child(history_row(
                    [
                        text("common.name"),
                        "PID".into(),
                        Meter::Cpu.label(),
                        Meter::Memory.label(),
                    ],
                    dark,
                    true,
                ));
            for (name, pid, cpu, mem) in &s.top {
                table = table.child(history_row(
                    [
                        name.clone(),
                        pid.to_string(),
                        format!("{cpu:.1} %"),
                        amount(*mem),
                    ],
                    dark,
                    false,
                ));
            }
        } else {
            table = table.child(text("settings.data.history.empty"));
        }
        let marker = active
            .filter(|s| h.cursor.is_some() && s.at >= start)
            .map(|s| (s.at - start) as f32 / h.span as f32);
        let mut body = div();
        if h.sender.as_ref().is_some_and(|s| s.is_closed()) {
            body = body.child(text("history.notSaved.other"));
        }
        body.size_full()
            .flex()
            .flex_col()
            .gap_2()
            .child(metrics)
            .child(
                panel(dark)
                    .flex_1()
                    .min_h_0()
                    .p_3()
                    .child(div().flex().justify_between().child(metric.label()).child(
                        if metric.percent_axis() {
                            "100 %".to_string()
                        } else {
                            rate(max as u64)
                        },
                    ))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(plot(series, max, metric.color(dark), true))
                            .when_some(marker, |d, x| {
                                d.child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left(relative(x))
                                        .w(px(1.))
                                        .bg(token("ink-2", dark)),
                                )
                            })
                            .child(points),
                    )
                    .child(ranges),
            )
            .child(table)
    }
}
fn history_row(values: [String; 4], dark: bool, header: bool) -> Div {
    div()
        .h_6()
        .flex_shrink_0()
        .flex()
        .items_center()
        .when(header, |d| {
            d.border_b_1()
                .border_color(token("stroke", dark))
                .text_color(token("ink-2", dark))
        })
        .children(
            values
                .into_iter()
                .map(|v| div().flex_1().min_w_0().truncate().child(v)),
        )
}

#[cfg(test)]
mod tests {
    use super::{HOUR, HistoryWrite, Sample, Timeline, restore_from, store_in};
    use argus_core::Snapshot;
    use std::{collections::VecDeque, fs};

    fn sample(at: i64) -> Sample {
        Sample {
            at,
            levels: [None; 5],
            memory: 0,
            top: Vec::new(),
            watch: None,
        }
    }
    fn snapshot(at: i64) -> Snapshot {
        Snapshot {
            seq: 5,
            timestamp: at,
            ..Default::default()
        }
    }
    fn times(samples: &VecDeque<Sample>) -> Vec<i64> {
        samples.iter().map(|s| s.at).collect()
    }

    #[test]
    fn a_chosen_moment_stays_until_it_expires_and_then_returns_to_live() {
        let mut timeline = Timeline::new(VecDeque::from([sample(1_000), sample(6_000)]), None);
        timeline.cursor = Some(1_000);
        timeline.push(&snapshot(HOUR + 500), true);
        assert_eq!(timeline.cursor, Some(1_000));
        assert_eq!(timeline.shown().map(|s| s.at), Some(1_000));

        timeline.push(&snapshot(HOUR + 5_500), true);
        assert_eq!(
            timeline.cursor, None,
            "an expired moment must not stay selected"
        );
        assert_eq!(
            timeline.shown().map(|s| s.at),
            timeline.samples.back().map(|s| s.at)
        );
    }

    #[test]
    fn a_clock_moving_back_drops_samples_from_the_future() {
        let mut timeline = Timeline::new(VecDeque::new(), None);
        for seconds in [100, 105, 110, 103] {
            timeline.push(&snapshot(seconds * 1_000), true);
        }
        let at = times(&timeline.samples);
        assert!(at.windows(2).all(|w| w[0] < w[1]), "{at:?}");
        assert!(
            at.iter().all(|t| (103_000 - HOUR..=103_000).contains(t)),
            "{at:?}"
        );
        assert_eq!(at, [100_000]);

        timeline.push(&snapshot(116_000), true);
        assert_eq!(times(&timeline.samples), [100_000, 116_000]);
    }

    #[test]
    fn restoring_after_a_clock_rewind_matches_live_history() {
        let dir = tempfile::tempdir().unwrap();
        let base = HOUR - 15_000;
        let (tx, rx) = smol::channel::unbounded();
        let mut timeline = Timeline::new(VecDeque::new(), None);
        timeline.sender = Some(tx);
        for offset in [0, 5_000, 10_000, 20_000, 3_000, 30_000] {
            timeline.push(&snapshot(base + offset), true);
        }
        let live = times(&timeline.samples);
        drop(timeline);
        store_in(dir.path(), base + 10_000, rx).unwrap();
        assert_eq!(live, [base, base + 30_000]);
        assert_eq!(times(&restore_from(dir.path(), base + 30_000)), live);
    }

    #[test]
    fn opening_after_an_offline_clock_change_retires_old_future_samples() {
        let dir = tempfile::tempdir().unwrap();
        let base = HOUR - 15_000;
        let (tx, rx) = smol::channel::unbounded();
        for at in [base, base + 5_000, base + 20_000] {
            tx.try_send(HistoryWrite::Record(sample(at))).unwrap();
        }
        drop(tx);
        store_in(dir.path(), base, rx).unwrap();
        let (tx, rx) = smol::channel::unbounded();
        drop(tx);
        store_in(dir.path(), base + 3_000, rx).unwrap();
        assert_eq!(times(&restore_from(dir.path(), base + 30_000)), [base]);
    }

    #[test]
    fn samples_written_after_an_interrupted_line_are_restored() {
        let dir = tempfile::tempdir().unwrap();
        let base = 10 * HOUR;
        let mut cut = sample(base + 2_500);
        cut.top.push(("Música".into(), 7, 1.5, 4096));
        let cut = serde_json::to_vec(&cut).unwrap();
        // Stop in the middle of "ú" so the fragment is not even valid UTF-8.
        let middle = cut.windows(2).position(|w| w == "ú".as_bytes()).unwrap() + 1;
        let mut file = serde_json::to_vec(&sample(base)).unwrap();
        file.push(b'\n');
        file.extend_from_slice(&cut[..middle]);
        fs::write(dir.path().join(format!("{}.jsonl", base / HOUR)), file).unwrap();

        let (tx, rx) = smol::channel::unbounded();
        tx.try_send(HistoryWrite::Record(sample(base + 5_000)))
            .unwrap();
        tx.try_send(HistoryWrite::Record(sample(base + 10_000)))
            .unwrap();
        drop(tx);
        store_in(dir.path(), base + 10_000, rx).unwrap();

        assert_eq!(
            times(&restore_from(dir.path(), base + 10_000)),
            [base, base + 5_000, base + 10_000]
        );
    }
}
