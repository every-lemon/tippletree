pub mod buffer;
pub mod input;
pub mod render;
pub mod terminal;

pub use buffer::{Attrs, Buffer, Cell, Color, DirtyRegion};
pub use input::{InputEvent, InputParser, KeyCode, KeyEvent, Modifiers, MouseButton, MouseEvent, MouseEventKind, ResizeEvent};
pub use render::DiffRenderer;
pub use terminal::{write_enter, write_leave, Terminal};
