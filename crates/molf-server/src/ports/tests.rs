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
    let node = parse_stat("1234 (node) S 1200 1234 1100 34816 1234 4194304 2 0 0 0").unwrap();
    assert_eq!(node, Process { pid: 1234, ppid: 1200, session: Some(1100) });
    let odd = parse_stat("77 (tmux: server (x) y) S 1 77 77 0 -1 4194560").unwrap();
    assert_eq!(odd, Process { pid: 77, ppid: 1, session: Some(77) });
    assert_eq!(parse_stat("garbage"), None);
    assert_eq!(socket_inode("socket:[41001]"), Some(41001));
    assert_eq!(socket_inode("pipe:[41001]"), None);
    assert_eq!(socket_inode("/dev/pts/3"), None);
    assert_eq!(parse_range("32768\t60999\n"), Some((32768, 60999)));
    assert_eq!(parse_range("x"), None);
}

#[test]
fn a_process_is_the_session_s_whose_program_it_descends_from_or_whose_session_it_is_in() {
    let p = |pid, ppid, session| Process { pid, ppid, session: Some(session) };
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
    let found = HashMap::from([(S1, vec![5173, 3000, 3000, 40123]), (S2, vec![45000])]);
    let tidy = tidy(found, Some((32768, 60999)));
    assert_eq!(tidy.get(&S1), Some(&vec![3000, 5173]));
    assert_eq!(tidy.get(&S2), None, "a session with only picked ports has none");
}

#[test]
fn lsof_says_each_process_s_listening_sockets() {
    let text =
        "p501\nf21\nn*:3000\nf22\nn127.0.0.1:9229\np502\nf9\nn[::1]:5173\nf10\nn192.168.1.5:7000\nn[fe80::1]:7001\n";
    assert_eq!(parse_lsof(text), [(501, 3000), (501, 9229), (502, 5173)]);
    assert_eq!(parse_ps("  PID  PPID\n    1     0\n  501     1\n bad line\n").len(), 2);
}

/// A port this test process listens on is its own session's, as the
/// kernel says it today.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_listening_socket_of_the_session_s_own_process_is_found() {
    let listener = (20000..20200).find_map(|port| std::net::TcpListener::bind(("127.0.0.1", port)).ok()).unwrap();
    let port = listener.local_addr().unwrap().port();
    let found = Ports::default().look(&[(S1, std::process::id())]).expect("a first look always answers");
    assert!(found.get(&S1).is_some_and(|ports| ports.contains(&port)), "{found:?} lacks {port}");
    let other = Ports::default().look(&[(S2, u32::MAX - 1)]).expect("a first look always answers");
    assert_eq!(other.get(&S2), None, "a session of no process has none");
}
