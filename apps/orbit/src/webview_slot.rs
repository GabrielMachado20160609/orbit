//! Espaço reservado na aba do navegador onde o WebView2 embutido é desenhado.
//!
//! O WebView é uma janela nativa filha da janela do Orbit, então o iced não o desenha: este
//! widget só ocupa a área e avisa o app (por `on_change`) sempre que a posição ou o tamanho
//! dela mudam, para o WebView acompanhar.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{tree, Tree, Widget};
use iced::advanced::{Clipboard, Shell};
use iced::event::{self, Event};
use iced::{mouse, Background, Color, Element, Length, Rectangle, Size, Theme};

use crate::browser::Viewport;

pub struct WebViewSlot<Message> {
    on_change: Box<dyn Fn(Viewport) -> Message>,
    background: Color,
}

impl<Message> WebViewSlot<Message> {
    pub fn new(background: Color, on_change: impl Fn(Viewport) -> Message + 'static) -> Self {
        Self {
            on_change: Box::new(on_change),
            background,
        }
    }
}

#[derive(Default)]
struct State {
    published: Option<Viewport>,
}

fn viewport_of(bounds: Rectangle) -> Viewport {
    Viewport {
        x: bounds.x.round(),
        y: bounds.y.round(),
        width: bounds.width.round(),
        height: bounds.height.round(),
    }
}

impl<Message, Renderer> Widget<Message, Theme, Renderer> for WebViewSlot<Message>
where
    Renderer: renderer::Renderer,
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fill)
    }

    fn on_event(
        &mut self,
        tree: &mut Tree,
        _event: Event,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) -> event::Status {
        let state = tree.state.downcast_mut::<State>();
        let viewport = viewport_of(layout.bounds());
        if state.published != Some(viewport) {
            state.published = Some(viewport);
            shell.publish((self.on_change)(viewport));
        }
        event::Status::Ignored
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        // Fundo neutro enquanto a pagina carrega (o WebView cobre esta area depois).
        renderer.fill_quad(
            renderer::Quad {
                bounds: layout.bounds(),
                ..renderer::Quad::default()
            },
            Background::Color(self.background),
        );
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        mouse::Interaction::default()
    }
}

impl<'a, Message: 'a, Renderer> From<WebViewSlot<Message>> for Element<'a, Message, Theme, Renderer>
where
    Renderer: renderer::Renderer + 'a,
{
    fn from(slot: WebViewSlot<Message>) -> Self {
        Element::new(slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewport_rounds_to_whole_pixels() {
        let v = viewport_of(Rectangle {
            x: 10.4,
            y: 99.6,
            width: 640.49,
            height: 480.5,
        });
        assert_eq!(
            v,
            Viewport {
                x: 10.0,
                y: 100.0,
                width: 640.0,
                height: 481.0
            }
        );
    }
}
