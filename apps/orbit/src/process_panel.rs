//! Painel de processos: arvore de processos de cada PTY (shells e agentes) do Orbit.
//!
//! A coleta roda numa thread propria (`sysinfo`) e so existe enquanto o painel esta aberto:
//! fechar o painel descarta o [`Collector`], o canal de parada desconecta e a thread sai
//! na hora, sem nenhum custo de CPU. A UI so consome o canal com `try_recv`.
//!
//! Toda a logica de montar a arvore, filtrar, ordenar e do fluxo "Encerrar" (Ctrl+C e depois
//! kill com confirmacao) e pura e testada sem tocar no sistema.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::i18n::tr;
use orbit_core::SessionId;

/// Intervalo entre coletas enquanto o painel esta visivel.
pub const COLLECT_INTERVAL: Duration = Duration::from_secs(2);
/// Tempo apos o Ctrl+C antes de oferecer o kill.
pub const KILL_GRACE: Duration = Duration::from_secs(3);

/// `true` onde a arvore de processos e coletada (Linux, macOS e Windows). Em outras plataformas
/// o painel abre como aviso informativo.
pub const SUPPORTED: bool = cfg!(any(unix, windows));

/// PTY a observar: sessao, titulo da aba e PID raiz do processo filho.
pub type RootSpec = (SessionId, String, u32);

/// Raiz compartilhada entre a UI (escreve) e a thread de coleta (le).
pub type SharedRoots = Arc<Mutex<Vec<RootSpec>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProcessSort {
    /// Ordem da arvore (por PID).
    #[default]
    Tree,
    Cpu,
    Memory,
}

/// Processo cru, ja desacoplado de `sysinfo` para poder testar a montagem da arvore.
#[derive(Debug, Clone, PartialEq)]
pub struct RawProc {
    pub ppid: Option<u32>,
    pub name: String,
    pub cpu: f32,
    pub rss: u64,
    pub run_secs: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProcRow {
    pub pid: u32,
    pub name: String,
    pub cpu: f32,
    pub rss: u64,
    pub run_secs: u64,
    pub depth: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub session: SessionId,
    pub title: String,
    /// Arvore achatada em pre-ordem (a raiz tem `depth == 0`).
    pub rows: Vec<ProcRow>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub groups: Vec<Group>,
}

impl Snapshot {
    pub fn contains_pid(&self, pid: u32) -> bool {
        self.groups
            .iter()
            .any(|g| g.rows.iter().any(|r| r.pid == pid))
    }

    pub fn process_count(&self) -> usize {
        self.groups.iter().map(|g| g.rows.len()).sum()
    }
}

/// Monta a arvore de cada raiz a partir da tabela de processos.
pub fn build_snapshot(roots: &[RootSpec], raw: &HashMap<u32, RawProc>) -> Snapshot {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for (&pid, p) in raw {
        if let Some(ppid) = p.ppid {
            children.entry(ppid).or_default().push(pid);
        }
    }
    for list in children.values_mut() {
        list.sort_unstable();
    }
    let mut groups = Vec::with_capacity(roots.len());
    for (session, title, root) in roots {
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        // Pilha explicita: (pid, profundidade); empilhamos os filhos ao contrario para
        // sair em ordem crescente de PID.
        let mut stack = vec![(*root, 0usize)];
        while let Some((pid, depth)) = stack.pop() {
            if !seen.insert(pid) {
                continue;
            }
            let Some(p) = raw.get(&pid) else { continue };
            rows.push(ProcRow {
                pid,
                name: p.name.clone(),
                cpu: p.cpu,
                rss: p.rss,
                run_secs: p.run_secs,
                depth,
            });
            if let Some(kids) = children.get(&pid) {
                for kid in kids.iter().rev() {
                    stack.push((*kid, depth + 1));
                }
            }
        }
        groups.push(Group {
            session: *session,
            title: title.clone(),
            rows,
        });
    }
    Snapshot { groups }
}

/// Busca por nome ou PID (sem diferenciar maiusculas).
pub fn row_matches(row: &ProcRow, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    row.name.to_lowercase().contains(&q) || row.pid.to_string().contains(&q)
}

/// Reordena os irmaos de cada no pelo consumo, mantendo a arvore coerente (pai antes dos
/// filhos), e aplica o filtro. Devolve as linhas a exibir.
pub fn view_rows(group: &Group, sort: ProcessSort, query: &str) -> Vec<ProcRow> {
    let ordered = match sort {
        ProcessSort::Tree => group.rows.clone(),
        ProcessSort::Cpu | ProcessSort::Memory => sort_siblings(&group.rows, sort),
    };
    ordered
        .into_iter()
        .filter(|r| row_matches(r, query))
        .collect()
}

fn sort_siblings(rows: &[ProcRow], sort: ProcessSort) -> Vec<ProcRow> {
    // `rows` esta em pre-ordem: o subtree de i vai ate o proximo indice com depth <= depth(i).
    fn key(r: &ProcRow, sort: ProcessSort) -> f64 {
        match sort {
            ProcessSort::Cpu => f64::from(r.cpu),
            ProcessSort::Memory => r.rss as f64,
            ProcessSort::Tree => 0.0,
        }
    }
    fn subtree_end(rows: &[ProcRow], start: usize) -> usize {
        let d = rows[start].depth;
        let mut i = start + 1;
        while i < rows.len() && rows[i].depth > d {
            i += 1;
        }
        i
    }
    fn walk(rows: &[ProcRow], lo: usize, hi: usize, sort: ProcessSort, out: &mut Vec<ProcRow>) {
        // Blocos de irmaos no intervalo [lo, hi): cada bloco comeca num indice de mesma
        // profundidade minima.
        if lo >= hi {
            return;
        }
        let base = rows[lo].depth;
        let mut blocks = Vec::new();
        let mut i = lo;
        while i < hi {
            let end = subtree_end(rows, i).min(hi);
            if rows[i].depth == base {
                blocks.push((i, end));
            }
            i = end;
        }
        blocks.sort_by(|a, b| {
            key(&rows[b.0], sort)
                .partial_cmp(&key(&rows[a.0], sort))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        for (start, end) in blocks {
            out.push(rows[start].clone());
            walk(rows, start + 1, end, sort, out);
        }
    }
    let mut out = Vec::with_capacity(rows.len());
    walk(rows, 0, rows.len(), sort, &mut out);
    out
}

pub fn fmt_cpu(cpu: f32) -> String {
    format!("{cpu:.1}%")
}

pub fn fmt_mem(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else {
        format!("{:.0} KB", b / KB)
    }
}

pub fn fmt_duration(secs: u64) -> String {
    let (d, h, m, s) = (
        secs / 86_400,
        (secs % 86_400) / 3600,
        (secs % 3600) / 60,
        secs % 60,
    );
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m:02}m")
    } else if m > 0 {
        format!("{m}m {s:02}s")
    } else {
        format!("{s}s")
    }
}

/// Estagio do botao "Encerrar" de uma linha.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KillStage {
    /// Ctrl+C enviado em `at`; ainda vivo.
    Interrupted(Instant),
    /// Kill oferecido; o proximo clique confirma.
    ConfirmKill,
}

/// O que a UI deve executar apos um clique em "Encerrar".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndAction {
    SendInterrupt,
    AskConfirm,
    Kill,
}

/// Rotulo do botao conforme o estagio (`None` = ainda nao clicado).
pub fn end_label(stage: Option<KillStage>, now: Instant) -> &'static str {
    match stage {
        None => tr("Encerrar"),
        Some(KillStage::Interrupted(at)) if now.duration_since(at) < KILL_GRACE => {
            tr("Ctrl+C enviado")
        }
        Some(KillStage::Interrupted(_)) => "Kill",
        Some(KillStage::ConfirmKill) => tr("Confirmar kill"),
    }
}

/// Avanca a maquina de estados num clique. Devolve o novo estagio e a acao.
pub fn end_click(stage: Option<KillStage>, now: Instant) -> (Option<KillStage>, EndAction) {
    match stage {
        None => (Some(KillStage::Interrupted(now)), EndAction::SendInterrupt),
        Some(KillStage::Interrupted(at)) if now.duration_since(at) < KILL_GRACE => {
            (Some(KillStage::Interrupted(now)), EndAction::SendInterrupt)
        }
        Some(KillStage::Interrupted(_)) => (Some(KillStage::ConfirmKill), EndAction::AskConfirm),
        Some(KillStage::ConfirmKill) => (None, EndAction::Kill),
    }
}

/// Coletor em thread propria. Soltar o valor encerra a thread.
pub struct Collector {
    rx: Receiver<Snapshot>,
    stop: Option<Sender<()>>,
    handle: Option<JoinHandle<()>>,
}

impl Collector {
    pub fn spawn(roots: SharedRoots) -> Self {
        let (tx, rx) = mpsc::channel();
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let handle = std::thread::Builder::new()
            .name("orbit-process-collector".into())
            .spawn(move || collect_loop(roots, tx, stop_rx))
            .ok();
        Self {
            rx,
            stop: Some(stop_tx),
            handle,
        }
    }

    /// Ultimo snapshot disponivel (descarta os intermediarios).
    pub fn latest(&self) -> Option<Snapshot> {
        let mut last = None;
        while let Ok(s) = self.rx.try_recv() {
            last = Some(s);
        }
        last
    }
}

impl Drop for Collector {
    fn drop(&mut self) {
        // Desconectar o canal acorda `recv_timeout` imediatamente e a thread termina.
        self.stop.take();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn refresh_kind() -> sysinfo::ProcessRefreshKind {
    sysinfo::ProcessRefreshKind::nothing()
        .with_cpu()
        .with_memory()
}

fn read_raw(system: &sysinfo::System) -> HashMap<u32, RawProc> {
    system
        .processes()
        .iter()
        .map(|(pid, p)| {
            (
                pid.as_u32(),
                RawProc {
                    ppid: p.parent().map(sysinfo::Pid::as_u32),
                    name: p.name().to_string_lossy().into_owned(),
                    cpu: p.cpu_usage(),
                    rss: p.memory(),
                    run_secs: p.run_time(),
                },
            )
        })
        .collect()
}

fn collect_loop(roots: SharedRoots, tx: Sender<Snapshot>, stop_rx: Receiver<()>) {
    let Ok(mut system) = sysinfo::System::new() else {
        return;
    };
    // O uso de CPU e um delta entre duas leituras: a primeira so serve de base.
    system.refresh_processes_specifics(sysinfo::ProcessesToUpdate::All, true, refresh_kind());
    if matches!(
        stop_rx.recv_timeout(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL * 2),
        Err(RecvTimeoutError::Disconnected) | Ok(())
    ) {
        return;
    }
    loop {
        system.refresh_processes_specifics(sysinfo::ProcessesToUpdate::All, true, refresh_kind());
        let specs = roots.lock().map(|r| r.clone()).unwrap_or_default();
        let snapshot = build_snapshot(&specs, &read_raw(&system));
        if tx.send(snapshot).is_err() {
            return;
        }
        match stop_rx.recv_timeout(COLLECT_INTERVAL) {
            Err(RecvTimeoutError::Timeout) => {}
            _ => return,
        }
    }
}

/// SIGKILL (ou equivalente) num PID. `true` se o sinal foi enviado.
pub fn kill_pid(pid: u32) -> bool {
    let target = sysinfo::Pid::from_u32(pid);
    let Ok(mut system) = sysinfo::System::new() else {
        return false;
    };
    system.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::Some(&[target]),
        true,
        sysinfo::ProcessRefreshKind::nothing(),
    );
    system.process(target).is_some_and(sysinfo::Process::kill)
}

/// Estado do painel mantido pelo `App`.
#[derive(Default)]
pub struct ProcessPanel {
    open: bool,
    pub query: String,
    pub sort: ProcessSort,
    pub snapshot: Option<Snapshot>,
    pub stages: HashMap<u32, KillStage>,
    roots: SharedRoots,
    collector: Option<Collector>,
}

impl ProcessPanel {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// `true` enquanto a thread de coleta existe.
    #[cfg(test)]
    pub fn is_collecting(&self) -> bool {
        self.collector.is_some()
    }

    pub fn open(&mut self, roots: Vec<RootSpec>) {
        self.open = true;
        self.set_roots(roots);
        if SUPPORTED && self.collector.is_none() {
            self.collector = Some(Collector::spawn(Arc::clone(&self.roots)));
        }
    }

    pub fn close(&mut self) {
        self.open = false;
        // Soltar o coletor para a thread.
        self.collector = None;
        self.snapshot = None;
        self.stages.clear();
        self.query.clear();
    }

    pub fn set_roots(&mut self, roots: Vec<RootSpec>) {
        if let Ok(mut guard) = self.roots.lock() {
            *guard = roots;
        }
    }

    /// Consome o snapshot novo (se houver) e limpa estagios de processos que sumiram.
    pub fn poll(&mut self) {
        let Some(latest) = self.collector.as_ref().and_then(Collector::latest) else {
            return;
        };
        self.stages.retain(|pid, _| latest.contains_pid(*pid));
        self.snapshot = Some(latest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn raw(ppid: Option<u32>, name: &str, cpu: f32, rss: u64) -> RawProc {
        RawProc {
            ppid,
            name: name.into(),
            cpu,
            rss,
            run_secs: 5,
        }
    }

    fn sample() -> (Vec<RootSpec>, HashMap<u32, RawProc>) {
        let sid = Uuid::new_v4();
        let sid2 = Uuid::new_v4();
        let mut m = HashMap::new();
        m.insert(10, raw(Some(1), "bash", 0.1, 4_000_000));
        m.insert(11, raw(Some(10), "node", 5.0, 90_000_000));
        m.insert(12, raw(Some(10), "cargo", 40.0, 30_000_000));
        m.insert(13, raw(Some(12), "rustc", 80.0, 500_000_000));
        m.insert(20, raw(Some(1), "zsh", 0.0, 3_000_000));
        m.insert(99, raw(Some(1), "outro", 1.0, 1));
        (
            vec![
                (sid, "agente".into(), 10),
                (sid2, "shell".into(), 20),
                (Uuid::new_v4(), "morta".into(), 777),
            ],
            m,
        )
    }

    #[test]
    fn builds_tree_per_root_with_depths() {
        let (roots, raw) = sample();
        let snap = build_snapshot(&roots, &raw);
        let pids: Vec<(u32, usize)> = snap.groups[0]
            .rows
            .iter()
            .map(|r| (r.pid, r.depth))
            .collect();
        assert_eq!(pids, vec![(10, 0), (11, 1), (12, 1), (13, 2)]);
        assert_eq!(snap.groups[1].rows.len(), 1);
        assert!(snap.groups[2].rows.is_empty());
        assert!(!snap.contains_pid(99));
        assert_eq!(snap.process_count(), 5);
    }

    #[test]
    fn cycles_do_not_loop_forever() {
        let sid = Uuid::new_v4();
        let mut m = HashMap::new();
        m.insert(1, raw(Some(2), "a", 0.0, 1));
        m.insert(2, raw(Some(1), "b", 0.0, 1));
        let snap = build_snapshot(&[(sid, "t".into(), 1)], &m);
        assert_eq!(snap.groups[0].rows.len(), 2);
    }

    #[test]
    fn sorts_siblings_by_cpu_and_memory_keeping_tree() {
        let (roots, raw) = sample();
        let snap = build_snapshot(&roots, &raw);
        let g = &snap.groups[0];
        let by_cpu: Vec<u32> = view_rows(g, ProcessSort::Cpu, "")
            .iter()
            .map(|r| r.pid)
            .collect();
        // cargo (40) antes de node (5); rustc fica sob cargo.
        assert_eq!(by_cpu, vec![10, 12, 13, 11]);
        let by_mem: Vec<u32> = view_rows(g, ProcessSort::Memory, "")
            .iter()
            .map(|r| r.pid)
            .collect();
        // node (90M) antes de cargo (30M).
        assert_eq!(by_mem, vec![10, 11, 12, 13]);
    }

    #[test]
    fn filters_by_name_or_pid() {
        let (roots, raw) = sample();
        let snap = build_snapshot(&roots, &raw);
        let g = &snap.groups[0];
        let by_name: Vec<u32> = view_rows(g, ProcessSort::Tree, "RUST")
            .iter()
            .map(|r| r.pid)
            .collect();
        assert_eq!(by_name, vec![13]);
        let by_pid: Vec<u32> = view_rows(g, ProcessSort::Tree, "11")
            .iter()
            .map(|r| r.pid)
            .collect();
        assert_eq!(by_pid, vec![11]);
        assert_eq!(view_rows(g, ProcessSort::Tree, "  ").len(), 4);
    }

    #[test]
    fn formats_numbers() {
        assert_eq!(fmt_cpu(12.345), "12.3%");
        assert_eq!(fmt_mem(512 * 1024), "512 KB");
        assert_eq!(fmt_mem(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(fmt_mem(3 * 1024 * 1024 * 1024), "3.00 GB");
        assert_eq!(fmt_duration(42), "42s");
        assert_eq!(fmt_duration(185), "3m 05s");
        assert_eq!(fmt_duration(7380), "2h 03m");
        assert_eq!(fmt_duration(100_000), "1d 3h");
    }

    #[test]
    fn end_flow_ctrl_c_then_kill_with_confirmation() {
        let t0 = Instant::now();
        let (s, a) = end_click(None, t0);
        assert_eq!(a, EndAction::SendInterrupt);
        assert_eq!(end_label(s, t0), "Ctrl+C enviado");
        // Antes do prazo, novo clique reenvia Ctrl+C.
        let (s2, a2) = end_click(s, t0 + Duration::from_secs(1));
        assert_eq!(a2, EndAction::SendInterrupt);
        let late = t0 + Duration::from_secs(1) + KILL_GRACE;
        assert_eq!(end_label(s2, late), "Kill");
        let (s3, a3) = end_click(s2, late);
        assert_eq!(a3, EndAction::AskConfirm);
        assert_eq!(end_label(s3, late), "Confirmar kill");
        let (s4, a4) = end_click(s3, late);
        assert_eq!(a4, EndAction::Kill);
        assert_eq!(s4, None);
    }

    #[cfg(unix)]
    #[test]
    fn collector_runs_only_while_open_and_sees_own_process() {
        let mut panel = ProcessPanel::default();
        let me = std::process::id();
        panel.open(vec![(Uuid::new_v4(), "teste".into(), me)]);
        assert!(panel.is_open() && panel.is_collecting());
        let deadline = Instant::now() + Duration::from_secs(5);
        while panel.snapshot.is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
            panel.poll();
        }
        let snap = panel.snapshot.clone().expect("snapshot em 5s");
        assert!(snap.contains_pid(me));
        panel.close();
        assert!(!panel.is_open() && !panel.is_collecting());
        assert!(panel.snapshot.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn kill_pid_terminates_child() {
        let mut child = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        assert!(kill_pid(child.id()));
        let status = child.wait().unwrap();
        assert!(!status.success());
    }
}
