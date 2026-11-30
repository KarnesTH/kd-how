pub struct Logo;

impl Logo {
    pub const STYLE: &str = "rounded";
    pub const LINES: &[[&str; 3]] = &[
        ["╷", "", ""],
        ["├──╮ ╭──╮ ╷ ╷ ╷", "", ""],
        ["│  │ │  │ │ │ │", "", ""],
        ["╵  ╵ ╰──╯ ╰─┴─╯", "", ""],
    ];
}
