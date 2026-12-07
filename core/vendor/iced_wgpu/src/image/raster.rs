use crate::core::Size;
use crate::core::image;
use crate::graphics;
use crate::image::atlas::{self, Atlas};

use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::{Arc, Weak};

pub type Image = graphics::image::Buffer;

/// Entry in cache corresponding to an image handle
#[derive(Debug)]
pub enum Memory {
    /// Image data on host
    Host(Image),
    /// Storage entry
    Device {
        entry: atlas::Entry,
        bind_group: Option<Arc<wgpu::BindGroup>>,
        allocation: Option<Weak<image::Memory>>,
    },
    Error(image::Error),
}

impl Memory {
    pub fn load(handle: &image::Handle) -> Self {
        match graphics::image::load(handle) {
            Ok(image) => Self::Host(image),
            Err(error) => Self::Error(error),
        }
    }

    pub fn dimensions(&self) -> Size<u32> {
        match self {
            Memory::Host(image) => {
                let (width, height) = image.dimensions();

                Size::new(width, height)
            }
            Memory::Device { entry, .. } => entry.size(),
            Memory::Error(_) => Size::new(1, 1),
        }
    }

    pub fn host(&self) -> Option<Image> {
        match self {
            Memory::Host(image) => Some(image.clone()),
            Memory::Device { .. } | Memory::Error(_) => None,
        }
    }
}

#[derive(Debug, Default)]
pub struct Cache {
    map: FxHashMap<image::Id, Memory>,
    hits: FxHashSet<image::Id>,
    should_trim: bool,
    /// Kumo: the `Handle::Rgba` entries in the shared atlas (see `trim`).
    rgba: FxHashSet<image::Id>,
}

impl Cache {
    pub fn get_mut(&mut self, handle: &image::Handle) -> Option<&mut Memory> {
        let _ = self.hits.insert(handle.id());

        self.map.get_mut(&handle.id())
    }

    pub fn insert(&mut self, handle: &image::Handle, memory: Memory) {
        let _ = self.map.insert(handle.id(), memory);
        let _ = self.hits.insert(handle.id());

        self.should_trim = true;
    }

    /// Kumo: see `rgba`.
    pub fn uploaded(&mut self, ids: impl IntoIterator<Item = image::Id>) {
        let map = &self.map;
        self.rgba.extend(ids.into_iter().filter(|id| map.contains_key(id)));
    }

    pub fn contains(&self, handle: &image::Handle) -> bool {
        self.map.contains_key(&handle.id())
    }

    pub fn trim(
        &mut self,
        atlas: &mut Atlas,
        on_drop: impl Fn(Arc<wgpu::BindGroup>),
    ) {
        // Kumo: upstream trims only when a new entry lands, so each camera's last frame stayed;
        // undrawn RGBA entries in the shared atlas go at once, since only they upload again in
        // the same frame (the rest decode or upload on the worker and would blink).
        let only_rgba = !self.should_trim;

        if only_rgba
            && self.rgba.iter().all(|id| {
                self.hits.contains(id) || self.map.get(id).is_some_and(pinned)
            })
        {
            for id in &self.rgba {
                let _ = self.hits.remove(id);
            }

            return;
        }

        let hits = &self.hits;
        let rgba = &mut self.rgba;

        self.map.retain(|id, memory| {
            // Retain active allocations
            if pinned(memory) {
                return true;
            }

            let retain = hits.contains(id) || only_rgba && !rgba.contains(id);

            if !retain {
                let _ = rgba.remove(id);

                log::debug!("Dropping image allocation: {id:?}");

                if let Memory::Device {
                    entry, bind_group, ..
                } = memory
                {
                    if let Some(bind_group) = bind_group.take() {
                        on_drop(bind_group);
                    } else {
                        atlas.remove(entry);
                    }
                }
            }

            retain
        });

        if only_rgba {
            // The others keep their hits for the next full trim, as upstream.
            for id in rgba.iter() {
                let _ = self.hits.remove(id);
            }
        } else {
            self.hits.clear();
        }

        self.should_trim = false;
    }
}

/// Kumo: an `image::Allocation` still holds the entry (upstream's test, shared with `trim`'s
/// early return).
fn pinned(memory: &Memory) -> bool {
    matches!(
        memory,
        Memory::Device { allocation: Some(allocation), .. }
            if allocation.strong_count() > 0
    )
}
