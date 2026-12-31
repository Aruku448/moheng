use super::*;
impl Frame<'_> {
    pub(super) fn round_nav(&mut self, x: f32, y: f32, right: bool, action: Option<Op>) {
        self.round_icon(
            [x, y],
            if right { Icon::Next } else { Icon::Back },
            action.map(op),
        );
    }
}
