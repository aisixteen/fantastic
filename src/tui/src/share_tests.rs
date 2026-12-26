//! #210: a thin client that attaches to a kernel without a terminal view is
//! told so and ends. These drive `share::listen` over the real socket and read
//! the wire, so they hold whatever the `share` module's internals look like.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, watch};

use crate::local::TUI;
use crate::share::{self, Down};
use crate::vm::{Frame, Frames, ViewId, VmIn};

async fn read_down<R: AsyncReadExt + Unpin>(r: &mut R) -> Option<Down> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).await.ok()?;
    let mut body = vec![0u8; u32::from_be_bytes(len) as usize];
    r.read_exact(&mut body).await.ok()?;
    serde_json::from_slice(&body).ok()
}

/// Run `f` with a scratch `cli` folder: the channel's socket file lives there.
fn in_scratch_dir(f: impl FnOnce(&Path)) {
    // one folder per call: the tests of this file run in parallel threads of one process
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let dir: PathBuf =
        std::env::temp_dir().join(format!("fantastic-share-test-{}-{n}", std::process::id()));
    let cli = dir.join(".fantastic/cli");
    std::fs::create_dir_all(&cli).expect("scratch dir");
    f(&cli);
    share::close(&cli);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn thin_clients_are_greeted_by_the_kernel_they_attach_to() {
    in_scratch_dir(|cli| {
        // A kernel with no terminal view: the client is told why, and ends.
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        rt.block_on(async {
            let (tx, _rx) = mpsc::channel(8);
            let (_ftx, frames) = watch::channel(None);
            let _owner = share::listen(tx, frames, false, cli).expect("listen");
            let stream = crate::local::connect(cli, TUI).await.expect("connect");
            let (mut r, _w) = stream.into_split();
            assert!(
                matches!(read_down(&mut r).await, Some(Down::Hello { .. })),
                "greeted first"
            );
            match read_down(&mut r).await {
                Some(Down::Bye(why)) => assert!(why.contains("without a terminal view"), "{why}"),
                other => panic!("expected a Bye, got {other:?}"),
            }
            assert!(
                read_down(&mut r).await.is_none(),
                "the client ends after the Bye"
            );
        });
        drop(rt);
        share::close(cli);

        // A kernel with a view: the client is greeted with a Hello, and no Bye.
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        rt.block_on(async {
            let (tx, _rx) = mpsc::channel(8);
            let (_ftx, frames) = watch::channel(None);
            let _owner = share::listen(tx, frames, true, cli).expect("listen");
            let stream = crate::local::connect(cli, TUI).await.expect("connect");
            let (mut r, _w) = stream.into_split();
            match read_down(&mut r).await {
                Some(Down::Hello { pid }) => assert_eq!(pid, std::process::id()),
                other => panic!("expected a Hello, got {other:?}"),
            }
        });
    });
}

/// The real client sends its size right after the Hello. The Bye must still reach it: the owner
/// does not drop the connection with that size unread (a reset could discard the Bye).
#[test]
fn a_client_that_sends_its_size_still_gets_the_bye() {
    in_scratch_dir(|cli| {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        rt.block_on(async {
            let (tx, _rx) = mpsc::channel(8);
            let (_ftx, frames) = watch::channel(None);
            let _owner = share::listen(tx, frames, false, cli).expect("listen");
            let stream = crate::local::connect(cli, TUI).await.expect("connect");
            let (mut r, mut w) = stream.into_split();
            assert!(
                matches!(read_down(&mut r).await, Some(Down::Hello { .. })),
                "greeted first"
            );
            let body = serde_json::to_vec(&share::Up::Size { w: 80, h: 24 }).expect("size");
            w.write_all(&(body.len() as u32).to_be_bytes())
                .await
                .expect("length");
            w.write_all(&body).await.expect("size body");
            match read_down(&mut r).await {
                Some(Down::Bye(why)) => assert!(why.contains("without a terminal view"), "{why}"),
                other => panic!("expected a Bye, got {other:?}"),
            }
        });
    });
}

/// A current-thread runtime and a hang guard around `f`.
fn on_a_runtime(f: impl std::future::Future<Output = ()>) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    rt.block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(20), f)
            .await
            .expect("the channel answered (hang guard)");
    });
}

type Reader = tokio::io::ReadHalf<crate::local::Stream>;
type Writer = tokio::io::WriteHalf<crate::local::Stream>;

async fn write_up(w: &mut Writer, m: &share::Up) {
    let body = serde_json::to_vec(m).expect("message");
    w.write_all(&(body.len() as u32).to_be_bytes())
        .await
        .expect("length");
    w.write_all(&body).await.expect("body");
}

/// A client that attached and said its size: its two halves, and the id the owner gave it.
async fn attached(
    cli: &Path,
    size: (u16, u16),
    input: &mut mpsc::Receiver<VmIn>,
) -> (Reader, Writer, ViewId) {
    let stream = crate::local::connect(cli, TUI).await.expect("connect");
    let (mut r, mut w) = stream.into_split();
    assert!(
        matches!(read_down(&mut r).await, Some(Down::Hello { .. })),
        "greeted first"
    );
    write_up(
        &mut w,
        &share::Up::Size {
            w: size.0,
            h: size.1,
        },
    )
    .await;
    match input.recv().await {
        Some(VmIn::Resize(id, cols, rows)) => {
            assert_eq!((cols, rows), size, "the size the client said");
            (r, w, id)
        }
        other => panic!("expected its size, got {other:?}"),
    }
}

fn frame(text: &str) -> Arc<Frame> {
    let mut buf = Buffer::empty(Rect::new(0, 0, 10, 1));
    buf.set_string(0, 0, text, ratatui::style::Style::default());
    Arc::new(Frame {
        buf,
        cursor: None,
        mouse: false,
    })
}

fn frames_of(by_view: &[(ViewId, &str)]) -> Option<Arc<Frames>> {
    Some(Arc::new(Frames {
        by_view: by_view.iter().map(|(v, t)| (*v, frame(t))).collect(),
    }))
}

fn text_of(buf: &Buffer) -> String {
    let text: String = (0..buf.area.width)
        .map(|x| buf.cell((x, 0)).expect("cell").symbol())
        .collect();
    text.trim_end().to_string()
}

/// Detaching one client tells it why and ends it; the others stay attached.
#[test]
fn a_detached_client_is_told_why_and_the_others_stay() {
    in_scratch_dir(|cli| {
        on_a_runtime(async {
            let (tx, mut input) = mpsc::channel(8);
            let (ftx, frames) = watch::channel(None);
            let owner = share::listen(tx, frames, true, cli).expect("listen");
            let (mut a, _aw, a_id) = attached(cli, (80, 24), &mut input).await;
            let (mut b, _bw, b_id) = attached(cli, (100, 30), &mut input).await;
            assert_ne!(a_id, b_id, "each client is a View of its own");

            owner.detach(a_id, "you left");
            match read_down(&mut a).await {
                Some(Down::Bye(why)) => assert_eq!(why, "you left"),
                other => panic!("expected a Bye, got {other:?}"),
            }
            assert!(read_down(&mut a).await.is_none(), "and its connection ends");
            match input.recv().await {
                Some(VmIn::Gone(id)) => assert_eq!(id, a_id, "the ViewModel drops that View"),
                other => panic!("expected Gone, got {other:?}"),
            }

            // gone already: nobody is told anything
            owner.detach(a_id, "again");
            ftx.send(frames_of(&[(b_id, "still here")])).expect("frame");
            match read_down(&mut b).await {
                Some(Down::Full { buf, .. }) => assert_eq!(text_of(&buf), "still here"),
                other => panic!("the other client gets its frame, got {other:?}"),
            }
        });
    });
}

/// A client gets the frame laid out for it: whole, then only the cells that changed; when
/// the ViewModel ends it is told so.
#[test]
fn a_client_gets_its_own_frames_until_the_view_model_ends() {
    in_scratch_dir(|cli| {
        on_a_runtime(async {
            let (tx, mut input) = mpsc::channel(8);
            let (ftx, frames) = watch::channel(None);
            let _owner = share::listen(tx, frames, true, cli).expect("listen");
            let (mut r, _w, id) = attached(cli, (10, 1), &mut input).await;
            let other = id + 1_000_000;

            ftx.send(frames_of(&[(other, "not yours"), (id, "hello")]))
                .expect("frame");
            match read_down(&mut r).await {
                Some(Down::Full { buf, .. }) => assert_eq!(text_of(&buf), "hello"),
                got => panic!("expected the whole frame, got {got:?}"),
            }
            ftx.send(frames_of(&[(other, "changed"), (id, "hellO")]))
                .expect("frame");
            match read_down(&mut r).await {
                Some(Down::Diff { cells, .. }) => {
                    let cells: Vec<_> =
                        cells.iter().map(|(x, y, c)| (*x, *y, c.symbol())).collect();
                    assert_eq!(cells, [(4, 0, "O")]);
                }
                got => panic!("expected the changed cell, got {got:?}"),
            }

            drop(ftx);
            match read_down(&mut r).await {
                Some(Down::Bye(why)) => assert_eq!(why, "the kernel's process ended"),
                got => panic!("expected a Bye, got {got:?}"),
            }
        });
    });
}

/// A client's keys reach the ViewModel as that client's; one that leaves, or sends what is
/// no message, is reported gone.
#[test]
fn a_clients_keys_are_its_own_and_a_client_that_ends_is_gone() {
    in_scratch_dir(|cli| {
        on_a_runtime(async {
            let (tx, mut input) = mpsc::channel(8);
            let (_ftx, frames) = watch::channel(None);
            let _owner = share::listen(tx, frames, true, cli).expect("listen");
            let (r, mut w, id) = attached(cli, (80, 24), &mut input).await;
            let paste = crossterm::event::Event::Paste("hi".into());
            write_up(&mut w, &share::Up::Event(paste.clone())).await;
            match input.recv().await {
                Some(VmIn::Event(from, e)) => assert_eq!((from, e), (id, paste)),
                other => panic!("expected the paste, got {other:?}"),
            }
            drop((r, w));
            match input.recv().await {
                Some(VmIn::Gone(gone)) => assert_eq!(gone, id),
                other => panic!("expected Gone, got {other:?}"),
            }

            let (mut r, mut w, id) = attached(cli, (80, 24), &mut input).await;
            w.write_all(&3u32.to_be_bytes()).await.expect("length");
            w.write_all(b"{no").await.expect("body");
            match input.recv().await {
                Some(VmIn::Gone(gone)) => assert_eq!(gone, id),
                other => panic!("expected Gone, got {other:?}"),
            }
            assert!(
                read_down(&mut r).await.is_none(),
                "its connection is closed"
            );
        });
    });
}

#[test]
fn a_channel_another_kernel_serves_is_not_taken() {
    in_scratch_dir(|cli| {
        on_a_runtime(async {
            let (tx, mut input) = mpsc::channel(8);
            let (_ftx, frames) = watch::channel(None);
            let _owner = share::listen(tx, frames, true, cli).expect("listen");
            let (tx2, _input2) = mpsc::channel(8);
            let (_ftx2, frames2) = watch::channel(None);
            let e = share::listen(tx2, frames2, true, cli)
                .err()
                .expect("the channel is served already");
            assert!(e.starts_with("could not open the TUI channel `"), "{e}");
            // the refused one looked whether the channel is live: that connection came and went
            match input.recv().await {
                Some(VmIn::Gone(_)) => {}
                other => panic!("expected Gone, got {other:?}"),
            }
            attached(cli, (80, 24), &mut input).await; // the first one still serves
        });
    });
}

/// A client that cannot attach says why, before it touches the terminal.
#[test]
fn attaching_where_no_view_is_served_says_why() {
    in_scratch_dir(|cli| {
        on_a_runtime(async {
            let store = cli.parent().expect("state folder").to_path_buf();
            let paths = crate::env::Paths::of(store.clone(), store);
            let e = share::attach(&paths, 7).await.expect_err("no channel");
            let e = format!("{e:#}");
            assert!(
                e.contains("(pid 7)") && e.contains("does not answer"),
                "{e}"
            );

            // something answers there, and it is no fantastic view
            let l = crate::local::bind(cli, TUI).expect("bind");
            let peer = tokio::spawn(async move {
                let (_r, mut w) = l.accept().await.expect("accept").into_split();
                let body = serde_json::to_vec(&Down::Bye("no".into())).expect("bye");
                w.write_all(&(body.len() as u32).to_be_bytes())
                    .await
                    .expect("length");
                w.write_all(&body).await.expect("body");
            });
            let e = share::attach(&paths, 7).await.expect_err("no Hello");
            assert!(e.to_string().contains("did not greet"), "{e:#}");
            peer.await.expect("the peer");
        });
    });
}
