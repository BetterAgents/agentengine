//! The components of one type.
use crate::{AnyComponent, Component};
use agentengine_reflect::{Reader, Reflect, StateHash, Value};
use std::any::Any;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// One page per word of the query mask. A clone can keep it until either copy writes.
type Pages<T> = Vec<Option<Arc<Vec<Option<T>>>>>;

/// A place for every entity, and a bit for every place that is in use.
pub(crate) struct Column<T> {
    items: Vec<Option<T>>,
    pages: Option<Pages<T>>,
    bits: Vec<u64>,
    version: u64,
    /// Another one has the same version, or it is empty. So the first change takes numbers that nobody else has.
    shared: bool,
}

impl<T> Column<T> {
    pub fn new(sparse: bool) -> Self {
        Self { items: Vec::new(), pages: sparse.then(Vec::new), bits: Vec::new(), version: 0, shared: true }
    }
}
impl<T: Clone> Clone for Column<T> {
    fn clone(&self) -> Self {
        Self {
            items: self.items.clone(),
            pages: self.pages.clone(),
            bits: self.bits.clone(),
            version: self.version,
            shared: true,
        }
    }
}

/// Where the versions of a column begin that goes its own way. They are only compared, so their order does not matter. The
/// multiples of this number lie so far apart that no column counts into those of another.
fn begin() -> u64 {
    static COLUMNS: AtomicU64 = AtomicU64::new(1);
    COLUMNS.fetch_add(1, Ordering::Relaxed).wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

impl<T: Component> Column<T> {
    fn change(&mut self) {
        if std::mem::take(&mut self.shared) {
            self.version = begin();
        }
        self.version = self.version.wrapping_add(1);
    }
    pub fn insert(&mut self, index: u32, item: T) -> Option<T> {
        let place = index as usize;
        if place / 64 >= self.bits.len() {
            self.bits.resize(place / 64 + 1, 0);
        }
        self.bits[place / 64] |= 1 << (place % 64);
        self.change();
        if let Some(pages) = &mut self.pages {
            if place / 64 >= pages.len() {
                pages.resize_with(place / 64 + 1, || None);
            }
            let page = pages[place / 64].get_or_insert_with(|| Arc::new(vec![None; 64]));
            return Arc::make_mut(page)[place % 64].replace(item);
        }
        if place >= self.items.len() {
            self.items.resize_with(place + 1, || None);
        }
        self.items[place].replace(item)
    }
    pub fn take(&mut self, index: u32) -> Option<T> {
        let place = index as usize;
        let item = if let Some(pages) = &mut self.pages {
            let page = pages.get_mut(place / 64)?;
            if self.bits[place / 64] & (1 << (place % 64)) == 0 {
                return None;
            }
            let item = Arc::make_mut(page.as_mut()?)[place % 64].take()?;
            if self.bits[place / 64].is_power_of_two() {
                *page = None;
            }
            item
        } else {
            self.items.get_mut(place)?.take()?
        };
        self.bits[place / 64] &= !(1 << (place % 64));
        self.change();
        Some(item)
    }
    pub fn get(&self, index: u32) -> Option<&T> {
        let place = index as usize;
        if let Some(item) = self.items.get(place) {
            return item.as_ref();
        }
        self.pages.as_ref()?.get(place / 64)?.as_ref()?[place % 64].as_ref()
    }
    pub fn get_mut(&mut self, index: u32) -> Option<&mut T> {
        self.change();
        let place = index as usize;
        if let Some(item) = self.items.get_mut(place) {
            return item.as_mut();
        }
        let page = self.pages.as_mut()?.get_mut(place / 64)?.as_mut()?;
        page[place % 64].as_ref()?;
        Arc::make_mut(page)[place % 64].as_mut()
    }
    /// By index. Places without an item cost nothing, so the few cameras among thousands of things are found at once.
    pub fn iter(&self) -> impl Iterator<Item = (u32, &T)> + '_ {
        let words = self.bits.iter().enumerate();
        let places = words.flat_map(|(word, bits)| {
            let rest = std::iter::successors(Some(*bits), |bits| Some(bits & bits.wrapping_sub(1)));
            rest.take_while(|bits| *bits != 0).map(move |bits| (word * 64) as u32 + bits.trailing_zeros())
        });
        places.filter_map(|index| Some((index, self.get(index)?)))
    }
    pub fn first(&self) -> Option<(u32, &T)> {
        let word = self.bits.iter().position(|bits| *bits != 0)?;
        let index = (word * 64) as u32 + self.bits[word].trailing_zeros();
        Some((index, self.get(index)?))
    }
    pub fn word(&self, word: usize) -> u64 {
        self.bits.get(word).copied().unwrap_or(0)
    }
    pub fn version(&self) -> u64 {
        self.version
    }
}

/// A column whose type is only known by name.
pub(crate) trait AnyColumn: Send + Sync {
    fn name(&self) -> &'static str;
    fn any(&self) -> &dyn Any;
    fn any_mut(&mut self) -> &mut dyn Any;
    fn into_any(self: Box<Self>) -> Box<dyn Any>;
    fn copy(&self) -> Box<dyn AnyColumn>;
    /// See [`Reflect::copy_state`].
    fn copy_state(&self, reader: &mut Reader) -> Option<Box<dyn AnyColumn>>;
    fn is_empty(&self) -> bool;
    fn item(&self, index: u32) -> Option<&dyn Reflect>;
    fn each(&self, visit: &mut dyn FnMut(u32, &dyn Reflect));
    fn lift(&self, index: u32) -> Option<AnyComponent>;
    fn remove(&mut self, index: u32);
    /// Change a component, or read one where none is.
    fn set(&mut self, index: u32, path: &[&str], value: &Value, reader: &mut Reader);
    /// See [`Reflect::drop_wishes`].
    fn drop_wishes(&mut self);
    fn hash(&self, hash: &mut StateHash);
}

impl<T: Component> AnyColumn for Column<T> {
    fn name(&self) -> &'static str {
        T::NAME
    }
    fn any(&self) -> &dyn Any {
        self
    }
    fn any_mut(&mut self) -> &mut dyn Any {
        self
    }
    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
    fn copy(&self) -> Box<dyn AnyColumn> {
        Box::new(self.clone())
    }
    fn copy_state(&self, reader: &mut Reader) -> Option<Box<dyn AnyColumn>> {
        let mut copy = |item: &Option<T>| item.copy_state(reader);
        let items = self.items.iter().map(&mut copy).collect::<Option<_>>()?;
        let pages = match &self.pages {
            None => None,
            Some(pages) => {
                let mut result = Vec::with_capacity(pages.len());
                for page in pages {
                    result.push(match page {
                        Some(page) => Some(Arc::new(page.iter().map(&mut copy).collect::<Option<_>>()?)),
                        None => None,
                    });
                }
                Some(result)
            }
        };
        Some(Box::new(Self { items, pages, bits: self.bits.clone(), version: self.version, shared: true }))
    }
    fn is_empty(&self) -> bool {
        self.bits.iter().all(|bits| *bits == 0)
    }
    fn item(&self, index: u32) -> Option<&dyn Reflect> {
        self.get(index).map(|item| item as &dyn Reflect)
    }
    fn each(&self, visit: &mut dyn FnMut(u32, &dyn Reflect)) {
        self.iter().for_each(|(index, item)| visit(index, item));
    }
    fn lift(&self, index: u32) -> Option<AnyComponent> {
        self.get(index).cloned().map(AnyComponent::new)
    }
    fn remove(&mut self, index: u32) {
        self.take(index);
    }
    fn set(&mut self, index: u32, path: &[&str], value: &Value, reader: &mut Reader) {
        if path.is_empty() && value.is_null() {
            self.take(index);
        } else if let Some(item) = self.get_mut(index) {
            item.set_at(path, value, reader);
        } else if path.is_empty() {
            if let Some(item) = T::from_value(value, reader) {
                self.insert(index, item);
            }
        } else {
            let whole = if let [field] = path { format!(", such as {{\"{field}\": {value}}}") } else { String::new() };
            reader.problem("the entity does not have it", format!("set the whole component first{whole}"));
        }
    }
    fn drop_wishes(&mut self) {
        if !T::has_wishes() {
            return;
        }
        let all: Vec<u32> = self.iter().map(|(index, _)| index).collect();
        all.into_iter().filter_map(|index| self.get_mut(index).map(T::drop_wishes)).for_each(drop);
    }
    fn hash(&self, hash: &mut StateHash) {
        let mut count = 0;
        for (index, item) in self.iter() {
            hash.word(index.into());
            item.hash_state(hash);
            count += 1;
        }
        hash.word(count);
    }
}
