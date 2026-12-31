//! Optional decoration layers. Plain themes skip the layers entirely.
use super::Palette;
use gpui_kit::*;

/// Theme artwork never owns the input handlers or layout of a control.
pub(super) struct Artwork {
    pub surface: fn() -> AnyElement,
    pub tint: fn(bool) -> AnyElement,
    pub frame: fn(bool) -> AnyElement,
    pub frame_radius: Pixels,
    pub active: fn() -> AnyElement,
    pub divider: fn(Option<Pixels>) -> AnyElement,
    pub highlight: fn() -> AnyElement,
    pub paint_bar: fn(Bounds<Pixels>, &mut Window, &App),
    pub logo: fn() -> AnyElement,
    pub signature: fn() -> AnyElement,
}

impl Palette {
    pub fn paint_bar(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &App) {
        if let Some(art) = self.style.artwork {
            (art.paint_bar)(bounds, window, cx);
        }
    }

    pub fn logo(&self, default: impl FnOnce() -> Div) -> AnyElement {
        match self.style.artwork {
            Some(art) => (art.logo)(),
            None => default().into_any_element(),
        }
    }

    pub fn separator_line(&self) -> Div {
        let line = div().h(px(1.)).w_full().flex_shrink_0();
        match self.style.artwork {
            Some(art) => line.child((art.divider)(None)),
            None => line.bg(self.separator),
        }
    }
}

/// These methods identify a UI role. Only the selected theme knows how it looks.
pub trait Themed: ParentElement + Styled + Sized {
    fn surface(self, p: &Palette) -> Self {
        match p.style.artwork {
            Some(art) => self.child((art.surface)()),
            None => self,
        }
    }

    fn tinted(self, p: &Palette) -> Self {
        match p.style.artwork {
            Some(art) => self.child((art.tint)(p.dark)),
            None => self,
        }
    }

    fn framed(self, p: &Palette, interactive: bool) -> Self {
        match p.style.artwork {
            Some(art) => self
                .rounded(art.frame_radius)
                .border_color(transparent_black())
                .child((art.frame)(interactive)),
            None => self,
        }
    }

    fn segment_group(self, p: &Palette) -> Self {
        if p.style.artwork.is_some() {
            self
        } else {
            self.overflow_hidden()
        }
    }

    /// Use on the active tab or segment with a stable element ID.
    fn active_tab(self, p: &Palette) -> Self {
        match p.style.artwork {
            Some(art) => self.tinted(p).child((art.active)()),
            None => self,
        }
    }

    fn divider(self, p: &Palette, top: Option<Pixels>) -> Self {
        match p.style.artwork {
            Some(art) => self.child((art.divider)(top)),
            None => self,
        }
    }

    fn highlighted(self, p: &Palette) -> Self {
        match p.style.artwork {
            Some(art) => self.child((art.highlight)()),
            None => self,
        }
    }

    fn data_font(self, p: &Palette) -> Self {
        if p.style.mono_grid { self.font_family(p.mono) } else { self }
    }

    fn primary_action(self, p: &Palette) -> Self {
        if p.style.artwork.is_some() {
            self.bg(p.segment_selected).highlighted(p)
        } else {
            self
        }
    }

    fn wordmark(self, p: &Palette) -> Self {
        match p.style.artwork {
            Some(art) => self.font_weight(FontWeight::EXTRA_BOLD).child((art.signature)()),
            None => self,
        }
    }
}

impl<T: ParentElement + Styled> Themed for T {}
