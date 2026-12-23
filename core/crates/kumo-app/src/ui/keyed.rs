//! A column whose rows keep their widget state by key wherever rows come or go; a plain column
//! draws it, so rows out of view are skipped.

use std::collections::HashMap;
use std::hash::Hash;

use iced::advanced::layout::{self, Layout};
use iced::advanced::mouse;
use iced::advanced::widget::tree::Tree;
use iced::advanced::widget::{Operation, tree};
use iced::advanced::{Clipboard, Shell, Widget};
use iced::advanced::{overlay, renderer};
use iced::widget::Column;
use iced::{Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector};

pub struct Keyed<'a, K, Message> {
    keys: Vec<K>,
    column: Column<'a, Message, Theme, Renderer>,
}

pub fn keyed<'a, K, Message>() -> Keyed<'a, K, Message> {
    Keyed {
        keys: Vec::new(),
        column: Column::new(),
    }
}

impl<'a, K, Message> Keyed<'a, K, Message> {
    pub fn push(mut self, key: K, row: impl Into<Element<'a, Message>>) -> Self {
        let row = row.into();
        // The column drops a void row, and its key must go with it.
        if !row.as_widget().size_hint().is_void() {
            self.keys.push(key);
            self.column = self.column.push(row);
        }
        self
    }

    pub fn padding(mut self, padding: impl Into<iced::Padding>) -> Self {
        self.column = self.column.padding(padding);
        self
    }

    pub fn spacing(mut self, spacing: impl Into<iced::Pixels>) -> Self {
        self.column = self.column.spacing(spacing);
        self
    }
}

/// The keys of the rows the tree was built for.
struct Keys<K>(Vec<K>);

/// A tag no widget has, so a new row's placeholder is always rebuilt by `Tree::diff`.
struct Fresh;

fn fresh() -> Tree {
    Tree {
        tag: tree::Tag::of::<Fresh>(),
        ..Tree::empty()
    }
}

/// Moves each old row's state to the place of its key among `new` (a fresh one for a new key).
fn rearrange<K: Copy + Eq + Hash>(rows: &mut Vec<Tree>, old: &[K], new: &[K]) {
    if rows.len() != old.len() {
        return;
    }
    let mut by_key: HashMap<K, Tree> = old.iter().copied().zip(rows.drain(..)).collect();
    rows.extend(new.iter().map(|k| by_key.remove(k).unwrap_or_else(fresh)));
}

impl<K, Message> Widget<Message, Theme, Renderer> for Keyed<'_, K, Message>
where
    K: Copy + Eq + Hash + 'static,
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Keys<K>>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Keys(self.keys.clone()))
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(
            &self.column as &dyn Widget<Message, Theme, Renderer>,
        )]
    }

    fn diff(&self, tree: &mut Tree) {
        let Keys(old) = tree.state.downcast_mut::<Keys<K>>();
        if *old != self.keys {
            rearrange(&mut tree.children[0].children, old, &self.keys);
            old.clone_from(&self.keys);
        }
        tree.children[0].diff(&self.column as &dyn Widget<Message, Theme, Renderer>);
    }

    fn size(&self) -> Size<Length> {
        self.column.size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.column.layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.column
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.column.update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.column.overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.column
            .mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.column.draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }
}

impl<'a, K, Message: 'a> From<Keyed<'a, K, Message>> for Element<'a, Message>
where
    K: Copy + Eq + Hash + 'static,
{
    fn from(keyed: Keyed<'a, K, Message>) -> Self {
        Element::new(keyed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(keys: &[u32]) -> Vec<Tree> {
        keys.iter()
            .map(|&k| {
                let mut t = Tree::empty();
                t.state = tree::State::new(k);
                t
            })
            .collect()
    }

    fn ids(rows: &[Tree]) -> Vec<Option<u32>> {
        rows.iter()
            .map(|t| match &t.state {
                tree::State::Some(s) => s.downcast_ref::<u32>().copied(),
                tree::State::None => None,
            })
            .collect()
    }

    #[test]
    fn a_window_sliding_by_one_keeps_each_rows_state() {
        let mut t = rows(&[1, 2, 3]);
        rearrange(&mut t, &[1, 2, 3], &[2, 3, 4]);
        assert_eq!(ids(&t), [Some(2), Some(3), None]);
    }

    #[test]
    fn duplicate_keys_give_every_row_a_tree() {
        let mut t = rows(&[1, 1, 2]);
        rearrange(&mut t, &[1, 1, 2], &[1, 2, 2]);
        assert_eq!(t.len(), 3);
        assert_eq!(ids(&t)[0], Some(1));
    }

    #[test]
    fn rows_not_built_for_the_old_keys_are_left_alone() {
        let mut t = rows(&[1, 2]);
        rearrange(&mut t, &[1, 2, 3], &[3, 2, 1]);
        assert_eq!(ids(&t), [Some(1), Some(2)]);
    }

    #[test]
    fn rows_put_above_and_between_keep_the_others_state() {
        let mut t = rows(&[5, 6, 7]);
        rearrange(&mut t, &[5, 6, 7], &[1, 2, 5, 9, 6, 7]);
        assert_eq!(ids(&t), [None, None, Some(5), None, Some(6), Some(7)]);
    }
}
