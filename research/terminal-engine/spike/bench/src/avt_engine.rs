//! avt, asciinema's terminal — the "small and focused" end of the field.
//! Included as a third data point: if the two big engines are close, the
//! interesting question is what a deliberately minimal one costs.

pub struct Engine {
    vt: avt::Vt,
}

impl Engine {
    pub fn new(cols: u16, rows: u16, scrollback_lines: usize) -> Self {
        let vt = avt::Vt::builder()
            .size(cols as usize, rows as usize)
            .scrollback_limit(scrollback_lines)
            .build();
        Self { vt }
    }

    pub fn feed(&mut self, data: &[u8]) {
        // avt takes str, so invalid utf-8 is dropped here rather than being
        // handled by the engine — a real difference, not a detail of the spike.
        self.vt.feed_str(&String::from_utf8_lossy(data));
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.vt.resize(cols as usize, rows as usize);
    }

    pub fn total_rows(&self) -> usize {
        self.vt.lines().count()
    }

    pub fn scrollback_rows(&self) -> usize {
        self.total_rows().saturating_sub(self.vt.size().1)
    }

    pub fn dump(&self) -> String {
        self.vt.text().join("\n")
    }
}
