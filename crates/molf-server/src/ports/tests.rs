use super::{linux::*, mac::*, *};

const S1: SessionId = SessionId(1);
const S2: SessionId = SessionId(2);

fn ports(listening: &HashMap<u64, u16>) -> Vec<(u64, u16)> {
    let mut all: Vec<(u64, u16)> = listening.iter().map(|(inode, port)| (*inode, *port)).collect();
    all.sort_unstable();
    all
}

#[test]
fn listening_sockets_are_read_from_proc_net_tcp() {
    let tcp = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:0BB8 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 41001 1 0000000000000000 100 0 0 10 0
   1: 00000000:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 41002 1 0000000000000000 100 0 0 10 0
   2: 0A00000A:2328 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 41003 1 0000000000000000 100 0 0 10 0
   3: 0100007F:0BB8 0100007F:D431 01 00000000:00000000 00:00000000 00000000  1000        0 41004 1 0000000000000000 20 4 30 10 -1
   4: 0100007F:0BBA 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 0 1 0000000000000000 100 0 0 10 0
";
    assert_eq!(
        ports(&parse_net(tcp)),
        [(41001, 3000), (41002, 8080)],
        "loopback and every address; not 10.0.0.10, not a connection, not a socket without an inode"
    );
    let tcp6 = "  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 00000000000000000000000001000000:1435 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 52001 1 0000000000000000 100 0 0 10 0
   1: 00000000000000000000000000000000:0BB9 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 52002 1 0000000000000000 100 0 0 10 0
   2: 0000000000000000FFFF00000100007F:1F91 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 52003 1 0000000000000000 100 0 0 10 0
   3: 000080FE00000000FFA1B2E5FEC3D4E5:1F92 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 52004 1 0000000000000000 100 0 0 10 0
";
    assert_eq!(
        ports(&parse_net(tcp6)),
        [(52001, 5173), (52002, 3001), (52003, 8081)],
        "::1, ::, ::ffff:127.0.0.1; not a link-local address"
    );
    assert!(parse_net("").is_empty());
    assert!(parse_net("header\n   0: garbage\n").is_empty());
}

#[test]
fn a_process_s_parent_and_session_survive_a_name_with_parentheses() {
    let node = parse_stat("1234 (node) S 1200 1230 1100 34816 1234 4194304 2 0 0 0").unwrap();
    assert_eq!(node, Process { pid: 1234, ppid: 1200, session: Some(1100), group: Some(1230) });
    let odd = parse_stat("77 (tmux: server (x) y) S 1 77 77 0 -1 4194560").unwrap();
    assert_eq!(odd, Process { pid: 77, ppid: 1, session: Some(77), group: Some(77) });
    assert_eq!(parse_stat("garbage"), None);
    assert_eq!(socket_inode("socket:[41001]"), Some(41001));
    assert_eq!(socket_inode("pipe:[41001]"), None);
    assert_eq!(socket_inode("/dev/pts/3"), None);
    assert_eq!(parse_range("32768\t60999\n"), Some((32768, 60999)));
    assert_eq!(parse_range("x"), None);
}

#[test]
fn a_process_is_the_session_s_whose_program_it_descends_from_or_whose_session_it_is_in() {
    let p = |pid, ppid, session| Process { pid, ppid, session: Some(session), group: None };
    let processes = [
        p(100, 50, 100), // S1's shell
        p(101, 100, 100),
        p(102, 101, 100), // `next dev` under `npm`
        p(103, 1, 100),   // started with `&`, its shell gone: reparented, still in the session
        p(104, 102, 999), // left the session but still a child
        p(200, 50, 200),  // S2's shell
        p(201, 200, 200),
        p(202, 1, 202), // `setsid`: nobody's
        p(300, 1, 300),
        p(400, 401, 400), // a loop, read while processes came and went
        p(401, 400, 401),
    ];
    let owners = owners(&processes, &[(S1, 100), (S2, 200)]);
    let mut of: Vec<(u32, SessionId)> = owners.into_iter().collect();
    of.sort_unstable();
    assert_eq!(of, [(100, S1), (101, S1), (102, S1), (103, S1), (104, S1), (200, S2), (201, S2)]);
}

#[test]
fn ports_are_sorted_once_each_without_those_the_kernel_picked() {
    let direct = |port| ListeningPort { port, detached: false };
    let found = HashMap::from([
        (
            S1,
            vec![direct(5173), direct(3000), direct(3000), direct(40123), ListeningPort { port: 3000, detached: true }],
        ),
        (S2, vec![direct(45000)]),
    ]);
    let tidy = tidy(found, Some((32768, 60999)));
    assert_eq!(tidy.get(&S1), Some(&vec![direct(3000), direct(5173)]));
    assert_eq!(tidy.get(&S2), None, "a session with only picked ports has none");
}

#[test]
fn lsof_says_each_process_s_listening_sockets() {
    let text =
        "p501\nf21\nn*:3000\nf22\nn127.0.0.1:9229\np502\nf9\nn[::1]:5173\nf10\nn192.168.1.5:7000\nn[fe80::1]:7001\n";
    assert_eq!(parse_lsof(text), [(501, 3000), (501, 9229), (502, 5173)]);
}

/// `ps -o pid=,ppid=,pgid=,uid=,ruid=,comm=`: every process, each with
/// its group, its program's name — a path with spaces, too — and whether
/// it is wholly our user's (D432): `sudo` in a job of ours, its real user
/// ours and its effective one root, is not, nor is the reverse.
#[test]
fn ps_says_every_process_with_its_group_name_and_whether_it_is_ours() {
    let text = "  PID  PPID  PGID UID RUID COMM\n    1     0     1    0    0 /sbin/launchd\n  501     1   501 1000 1000 /usr/local/bin/node\n 502 501 501 1000 1000 /Applications/Some App.app/Contents/MacOS/claude\n 503 501 501 0 1000 /usr/bin/sudo\n 505 1 505 1000 0 /usr/bin/odd\n 504 1 504 1000 1000\n bad line\n";
    let found = parse_ps(text, 1000);
    let named: Vec<(u32, Option<u32>, &str, bool)> =
        found.iter().map(|ps| (ps.process.pid, ps.process.group, ps.name.as_str(), ps.ours)).collect();
    assert_eq!(
        named,
        [
            (1, Some(1), "launchd", false),
            (501, Some(501), "node", true),
            (502, Some(501), "claude", true),
            (503, Some(501), "sudo", false),
            (505, Some(505), "odd", false),
            (504, Some(504), "", true),
        ]
    );
    assert_eq!(found[2].process.ppid, 501);
}

/// A port this test process listens on is its own session's, as the
/// kernel says it today.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_listening_socket_of_the_session_s_own_process_is_found() {
    let listener = (20000..20200).find_map(|port| std::net::TcpListener::bind(("127.0.0.1", port)).ok()).unwrap();
    let port = listener.local_addr().unwrap().port();
    let found =
        Ports::default().look(&[root(S1, Some(std::process::id()), "", 0)], true).expect("a first look always answers");
    assert!(
        found.get(&S1).is_some_and(|ports| ports.iter().any(|p| p.port == port && !p.detached)),
        "{found:?} lacks {port}"
    );
    let other =
        Ports::default().look(&[root(S2, Some(u32::MAX - 1), "", 0)], true).expect("a first look always answers");
    assert_eq!(other.get(&S2), None, "a session of no process has none");
}

fn root(id: SessionId, pid: Option<u32>, cwd: &str, active: u64) -> SessionRoot {
    SessionRoot { id, pid, cwd: cwd.into(), active }
}

#[test]
fn cwd_ties_choose_recent_activity_and_require_whole_components() {
    let sessions = [root(S1, None, "/work/app", 8), root(S2, None, "/work/app", 9)];
    assert_eq!(cwd_owner(Path::new("/work/app/src"), &sessions), Some(S2));
    assert_eq!(cwd_owner(Path::new("/work/apple"), &sessions), None);
    assert_eq!(cwd_owner(Path::new("/elsewhere"), &sessions), None);
    assert_eq!(cwd_owner(Path::new("/work/app"), &[root(S1, None, "", 99)]), None);
}

#[test]
fn lsof_cwd_names_are_paths_and_uid_checks_fail_closed() {
    assert_eq!(
        parse_cwds("p12\nfcwd\nn/work/a b:c\np13\nn/work/nested\n"),
        HashMap::from([(12, PathBuf::from("/work/a b:c")), (13, PathBuf::from("/work/nested"))])
    );
    assert!(same_user("Name: node\nUid:\t1000\t1000\t1000\t1000\n", 1000));
    for status in ["", "Uid: 1000", "Uid: 1000 0 1000 1000", "Uid: 1000 1000 0 1000", "Uid: 1001 1001 1001 1001"] {
        assert!(!same_user(status, 1000), "{status}");
    }
}

#[cfg(target_os = "linux")]
mod proc_fixtures {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    fn process(root: &Path, pid: u32, ppid: u32, sid: u32, uid: u32, cwd: &str, inode: u64) {
        let dir = root.join(pid.to_string());
        fs::create_dir_all(dir.join("fd")).unwrap();
        fs::write(dir.join("stat"), format!("{pid} (node) S {ppid} {pid} {sid} 0")).unwrap();
        fs::write(dir.join("status"), format!("Uid: {uid} {uid} {uid} {uid}\n")).unwrap();
        symlink(cwd, dir.join("cwd")).unwrap();
        symlink(format!("socket:[{inode}]"), dir.join("fd/3")).unwrap();
    }

    /// A process in the group `group`, called `name`, holding the socket
    /// `inode` when there is one.
    fn grouped(root: &Path, (pid, ppid, group, sid): (u32, u32, u32, u32), cwd: &str, inode: Option<u64>, name: &str) {
        let dir = root.join(pid.to_string());
        fs::create_dir_all(dir.join("fd")).unwrap();
        fs::write(dir.join("stat"), format!("{pid} ({name}) S {ppid} {group} {sid} 0")).unwrap();
        fs::write(dir.join("status"), "Uid: 1000 1000 1000 1000\n").unwrap();
        fs::write(dir.join("comm"), format!("{name}\n")).unwrap();
        symlink(cwd, dir.join("cwd")).unwrap();
        if let Some(inode) = inode {
            symlink(format!("socket:[{inode}]"), dir.join("fd/3")).unwrap();
        }
    }

    /// D432: who holds a port for a session is the scan's answer for that
    /// port — the session's listeners — with the members of their groups,
    /// whose each is and what each is called; another session's listener
    /// is none of it.
    #[test]
    fn the_holders_of_a_port_are_the_session_s_with_their_groups() {
        let temp = tempfile::tempdir().unwrap();
        let proc = temp.path();
        fs::create_dir_all(proc.join("net")).unwrap();
        fs::write(
            proc.join("net/tcp"),
            "header\n\
            0: 0100007F:0FA0 00000000:0000 0A 0 0 0 1000 0 41\n\
            1: 0100007F:0FA1 00000000:0000 0A 0 0 0 1000 0 42\n",
        )
        .unwrap();
        grouped(proc, (10, 1, 10, 10), "/work", None, "bash");
        // `npm run dev`, a job of S1's shell, and its server on 4000.
        grouped(proc, (101, 10, 101, 10), "/work", None, "npm");
        grouped(proc, (102, 101, 101, 10), "/work", Some(41), "node");
        // S2's server on 4001.
        grouped(proc, (20, 1, 20, 20), "/other", None, "bash");
        grouped(proc, (201, 20, 201, 20), "/other", Some(42), "node");
        let sessions = [root(S1, Some(10), "/work", 1), root(S2, Some(20), "/other", 1)];
        let held = super::super::linux::holders(proc, &sessions, S1, 4000, 1000);
        assert_eq!(held.listeners, [102]);
        let mut mine: Vec<u32> = held.mine.iter().copied().collect();
        mine.sort_unstable();
        assert_eq!(mine, [101, 102], "the listener and its group");
        assert_eq!(held.names.get(&101).map(String::as_str), Some("npm"));
        assert!(held.processes.iter().any(|p| p.pid == 102 && p.group == Some(101)));
        let other = super::super::linux::holders(proc, &sessions, S1, 4001, 1000);
        assert!(other.listeners.is_empty(), "S2's server is not S1's to stop");
        assert_eq!(super::super::linux::holders(proc, &sessions, S2, 4001, 1000).listeners, [201]);
        assert!(super::super::linux::holders(proc, &sessions, S1, 4002, 1000).listeners.is_empty(), "nobody");
        assert_eq!(super::super::linux::still(proc, 4000, &[101, 102]), [102]);
        fs::remove_file(proc.join("102/fd/3")).unwrap();
        assert!(super::super::linux::still(proc, 4000, &[102]).is_empty(), "let go of");
    }

    #[test]
    fn detached_listeners_use_cwd_longest_prefix_then_activity() {
        let temp = tempfile::tempdir().unwrap();
        let proc = temp.path();
        process(proc, 101, 1, 101, 1000, "/work/app/src", 41);
        process(proc, 102, 1, 102, 1000, "/work/apple", 42);
        let listening = HashMap::from([(41, 4000), (42, 4001)]);
        let mut sessions = vec![root(S1, Some(10), "/work/app", 10)];
        let detached = vec![ListeningPort { port: 4000, detached: true }];
        assert_eq!(attribute(proc, &sessions, &listening, 1000), HashMap::from([(S1, detached.clone())]));
        sessions.push(root(S2, Some(20), "/work/app/src", 1));
        assert_eq!(attribute(proc, &sessions, &listening, 1000), HashMap::from([(S2, detached.clone())]));
        sessions[1].cwd = "/work/app".into();
        assert_eq!(attribute(proc, &sessions, &listening, 1000), HashMap::from([(S1, detached.clone())]));
        sessions[1].active = 11;
        assert_eq!(attribute(proc, &sessions, &listening, 1000), HashMap::from([(S2, detached)]));
    }

    #[test]
    fn ancestry_and_kernel_session_win_and_foreign_users_never_match() {
        let temp = tempfile::tempdir().unwrap();
        let proc = temp.path();
        let sessions = [root(S1, Some(10), "/work", 1), root(S2, Some(20), "/work/app", 20)];
        process(proc, 101, 10, 101, 1000, "/work/app", 41);
        process(proc, 102, 1, 10, 1000, "/work/app", 42);
        process(proc, 103, 1, 103, 1001, "/work/app", 43);
        process(proc, 104, 20, 20, 1001, "/work/app", 44);
        let listening = HashMap::from([(41, 4000), (42, 4001), (43, 4002), (44, 4003)]);
        assert_eq!(
            attribute(proc, &sessions, &listening, 1000),
            HashMap::from([(
                S1,
                vec![ListeningPort { port: 4000, detached: false }, ListeningPort { port: 4001, detached: false }]
            )])
        );
        fs::remove_file(proc.join("101/status")).unwrap();
        fs::remove_file(proc.join("102/fd/3")).unwrap();
        assert!(attribute(proc, &sessions, &listening, 1000).is_empty());
    }

    #[test]
    fn proc_scan_filters_ephemeral_and_unreachable_sockets_before_attribution() {
        let temp = tempfile::tempdir().unwrap();
        let proc = temp.path();
        fs::create_dir_all(proc.join("net")).unwrap();
        fs::create_dir_all(proc.join("sys/net/ipv4")).unwrap();
        fs::write(proc.join("sys/net/ipv4/ip_local_port_range"), "32768 60999").unwrap();
        fs::write(
            proc.join("net/tcp"),
            "header\n\
            0: 0100007F:0FA0 00000000:0000 0A 0 0 0 1000 0 41\n\
            1: 0100007F:9C40 00000000:0000 0A 0 0 0 1000 0 42\n\
            2: 0A00000A:0FA1 00000000:0000 0A 0 0 0 1000 0 43\n",
        )
        .unwrap();
        process(proc, 101, 1, 101, 1000, "/work/app", 41);
        process(proc, 102, 1, 102, 1000, "/work/app", 42);
        process(proc, 103, 1, 103, 1000, "/work/app", 43);
        let mut scanner = Ports::default();
        let mut sessions = [root(S1, None, "/work", 1), root(S2, None, "/work", 2)];
        assert!(scanner.look_in(proc, &sessions, false, 1000).unwrap().contains_key(&S2));
        sessions[0].active = 3;
        assert!(scanner.look_in(proc, &sessions, false, 1000).is_none(), "output reuses the inode cache");
        assert!(
            scanner.look_in(proc, &sessions, true, 1000).unwrap().contains_key(&S1),
            "periodic refresh reassigns an unchanged socket on activity"
        );
        sessions[0].cwd = "/other".into();
        assert!(
            scanner.look_in(proc, &sessions, true, 1000).unwrap().contains_key(&S2),
            "periodic refresh notices session cwd changes"
        );
        fs::remove_file(proc.join("101/cwd")).unwrap();
        symlink("/elsewhere", proc.join("101/cwd")).unwrap();
        assert!(
            scanner.look_in(proc, &sessions, true, 1000).unwrap().is_empty(),
            "periodic refresh notices listener cwd changes"
        );
        fs::remove_file(proc.join("101/cwd")).unwrap();
        symlink("/work/app", proc.join("101/cwd")).unwrap();
        let listening = listening(proc);
        assert_eq!(listening, HashMap::from([(41, 4000)]));
        assert_eq!(
            attribute(proc, &[root(S1, None, "/work", 1)], &listening, 1000),
            HashMap::from([(S1, vec![ListeningPort { port: 4000, detached: true }])])
        );
    }
}
