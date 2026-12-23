use crate::{Board, Camera, HEIGHT, WIDTH};
use canvas_engine::{Command, Connector, Editor, Port, Rectangle, Side};

pub const CASES: [&str; 6] = [
    "pan-1k",
    "pan-10k",
    "zoom-10k",
    "drag-1k",
    "drag-10k",
    "overview-10k",
];

pub fn board(cards: usize) -> Board {
    let mut editor = Editor::default();
    let columns = if cards == 1000 { 50 } else { 100 };
    for i in 0..cards {
        let x = (i % columns) as f64 * 80.;
        let y = (i / columns) as f64 * 76.;
        editor
            .apply(Command::Rectangle(Rectangle {
                id: i as u32,
                origin: [x + 10., y + 10.],
                size: [60., 56.],
            }))
            .unwrap();
    }
    for i in (0..cards as u32).step_by(2) {
        editor
            .apply(Command::Connect(Connector {
                id: cards as u32 + i,
                start: Port {
                    rect: i,
                    side: Side::Right,
                },
                end: Port {
                    rect: i + 1,
                    side: Side::Left,
                },
            }))
            .unwrap();
    }
    Board::new(editor)
}

// Use integer phases to keep the sampled camera/input sequence identical.
pub fn sample(board: &mut Board, name: &str, frame: usize) -> Camera {
    let t = frame as f64;
    match name {
        "pan-1k" | "pan-10k" => Camera {
            origin: [160. + t * 2.5, 152. + t * 0.75],
            scale: 1.,
        },
        "zoom-10k" => {
            let scale = 0.5 + t / 64.;
            Camera {
                origin: [1600. - 640. / scale, 1000. - 384. / scale],
                scale,
            }
        }
        "drag-1k" | "drag-10k" => {
            board.drag([493. + t * 1.75, 402. + t * 0.875]).unwrap();
            Camera {
                origin: [160., 152.],
                scale: 1.,
            }
        }
        "overview-10k" => {
            let scale = (f64::from(HEIGHT) - 48.) / 7600.;
            Camera {
                origin: [
                    4000. - f64::from(WIDTH) / 2. / scale + t - 60.,
                    -24. / scale,
                ],
                scale,
            }
        }
        _ => unreachable!(),
    }
}
