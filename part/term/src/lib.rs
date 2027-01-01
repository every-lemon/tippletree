pub mod buffer;
pub mod input;
pub mod layout;
pub mod render;
pub mod style;
pub mod terminal;
pub mod widgets;

pub use buffer::{char_width, Attrs, Buffer, Cell, Color, DirtyRegion};
pub use input::{
    InputEvent, InputParser, KeyCode, KeyEvent, Modifiers, MouseButton, MouseEvent,
    MouseEventKind, ResizeEvent,
};
pub use layout::{split_horizontal, split_vertical, Constraint, Direction, Layout, Rect};
pub use render::DiffRenderer;
pub use style::{merge_spans, Alignment, Line, Modifier, Span, Style};
pub use terminal::{
    terminal_size, write_enter, write_leave, Terminal, DISABLE_BRACKETED_PASTE, DISABLE_MOUSE,
    ENABLE_BRACKETED_PASTE, ENABLE_MOUSE, ENTER_ALTERNATE_SCREEN, HIDE_CURSOR,
    LEAVE_ALTERNATE_SCREEN, SHOW_CURSOR,
};
pub use widgets::{
    Block, LineInput, List, Overlay, Paragraph, Scrollbar, Table, TextArea,
};
