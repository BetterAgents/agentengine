//! Which components `World::each` hands out.
use crate::column::{AnyColumn, Column};
use crate::{Component, Entity, World};
use std::any::TypeId;
use std::marker::PhantomData;

/// `&T`, `&mut T`, `Option<&T>`, `Option<&mut T>`, `Without<T>`, [`AnyOf`], or up to eight of them in a tuple.
///
/// The columns leave the world while it is visited, which is why the borrow checker allows several
/// `&mut` at once, and why one query cannot name a type twice.
pub trait Query {
    type Held;
    type Item<'a>;
    /// `None` when no entity can have it.
    #[doc(hidden)]
    fn take(world: &mut World) -> Option<Self::Held>;
    #[doc(hidden)]
    fn narrow(held: &Self::Held, word: usize, bits: u64) -> u64;
    #[doc(hidden)]
    fn item(held: &mut Self::Held, index: u32) -> Option<Self::Item<'_>>;
    #[doc(hidden)]
    fn give(held: Self::Held, world: &mut World);
}

/// Leaves out the entities that have this component.
pub struct Without<T>(PhantomData<T>);

/// Visit each entity that has at least one of these components, once. `AnyOf<(A, B)>` gives
/// `(Option<&A>, Option<&B>)`, in the same order as the types.
pub struct AnyOf<T>(PhantomData<T>);

/// A column on loan, with its place in the world.
#[doc(hidden)]
pub struct Loan<T>(usize, Box<Column<T>>);

fn borrow<T: Component>(world: &mut World) -> Option<Loan<T>> {
    let place = *world.by_type.get(&TypeId::of::<T>())?;
    let column = world.columns[place].take();
    let column = column.unwrap_or_else(|| panic!("the query takes `{}` twice", T::NAME));
    Some(Loan(place, column.into_any().downcast().expect("a column has the type of its key")))
}

fn give_back<T: Component>(Loan(place, column): Loan<T>, world: &mut World) {
    world.columns[place] = Some(column as Box<dyn AnyColumn>);
}

impl<T: Component> Query for &T {
    type Held = Loan<T>;
    type Item<'a> = &'a T;
    fn take(world: &mut World) -> Option<Loan<T>> {
        borrow(world)
    }
    fn narrow(held: &Loan<T>, word: usize, bits: u64) -> u64 {
        bits & held.1.word(word)
    }
    fn item(held: &mut Loan<T>, index: u32) -> Option<&T> {
        held.1.get(index)
    }
    fn give(held: Loan<T>, world: &mut World) {
        give_back(held, world);
    }
}

impl<T: Component> Query for &mut T {
    type Held = Loan<T>;
    type Item<'a> = &'a mut T;
    fn take(world: &mut World) -> Option<Loan<T>> {
        borrow(world)
    }
    fn narrow(held: &Loan<T>, word: usize, bits: u64) -> u64 {
        bits & held.1.word(word)
    }
    fn item(held: &mut Loan<T>, index: u32) -> Option<&mut T> {
        held.1.get_mut(index)
    }
    fn give(held: Loan<T>, world: &mut World) {
        give_back(held, world);
    }
}

impl<T: Component> Query for Option<&T> {
    type Held = Option<Loan<T>>;
    type Item<'a> = Option<&'a T>;
    fn take(world: &mut World) -> Option<Option<Loan<T>>> {
        Some(borrow(world))
    }
    fn narrow(_: &Option<Loan<T>>, _: usize, bits: u64) -> u64 {
        bits
    }
    fn item(held: &mut Option<Loan<T>>, index: u32) -> Option<Option<&T>> {
        Some(held.as_ref().and_then(|loan| loan.1.get(index)))
    }
    fn give(held: Option<Loan<T>>, world: &mut World) {
        held.into_iter().for_each(|loan| give_back(loan, world));
    }
}

impl<T: Component> Query for Option<&mut T> {
    type Held = Option<Loan<T>>;
    type Item<'a> = Option<&'a mut T>;
    fn take(world: &mut World) -> Option<Option<Loan<T>>> {
        Some(borrow(world))
    }
    fn narrow(_: &Option<Loan<T>>, _: usize, bits: u64) -> u64 {
        bits
    }
    fn item(held: &mut Option<Loan<T>>, index: u32) -> Option<Option<&mut T>> {
        Some(held.as_mut().and_then(|loan| loan.1.get_mut(index)))
    }
    fn give(held: Option<Loan<T>>, world: &mut World) {
        held.into_iter().for_each(|loan| give_back(loan, world));
    }
}

impl<T: Component> Query for Without<T> {
    type Held = Option<Loan<T>>;
    type Item<'a> = ();
    fn take(world: &mut World) -> Option<Option<Loan<T>>> {
        Some(borrow(world))
    }
    fn narrow(held: &Option<Loan<T>>, word: usize, bits: u64) -> u64 {
        bits & !held.as_ref().map_or(0, |loan| loan.1.word(word))
    }
    fn item(_: &mut Option<Loan<T>>, _: u32) -> Option<()> {
        Some(())
    }
    fn give(held: Option<Loan<T>>, world: &mut World) {
        held.into_iter().for_each(|loan| give_back(loan, world));
    }
}

macro_rules! tuples {
    ($(($($q:ident $n:tt),+))*) => {$(
        impl<$($q: Query),+> Query for ($($q,)+) {
            type Held = ($($q::Held,)+);
            type Item<'a> = ($($q::Item<'a>,)+);
            #[allow(non_snake_case)]
            fn take(world: &mut World) -> Option<Self::Held> {
                // All of them, so that those which are there can be given back.
                $(let $q = $q::take(world);)+
                match ($($q,)+) {
                    ($(Some($q),)+) => Some(($($q,)+)),
                    ($($q,)+) => {
                        $($q.into_iter().for_each(|held| $q::give(held, world));)+
                        None
                    }
                }
            }
            fn narrow(held: &Self::Held, word: usize, bits: u64) -> u64 {
                $(let bits = $q::narrow(&held.$n, word, bits);)+
                bits
            }
            fn item(held: &mut Self::Held, index: u32) -> Option<Self::Item<'_>> {
                Some(($($q::item(&mut held.$n, index)?,)+))
            }
            fn give(held: Self::Held, world: &mut World) { $($q::give(held.$n, world);)+ }
        }

        impl<$($q: Component),+> Query for AnyOf<($($q,)+)> {
            type Held = ($(Option<Loan<$q>>,)+);
            type Item<'a> = ($(Option<&'a $q>,)+);
            fn take(world: &mut World) -> Option<Self::Held> {
                let held = ($(borrow::<$q>(world),)+);
                ($(held.$n.is_some())||+).then_some(held)
            }
            fn narrow(held: &Self::Held, word: usize, bits: u64) -> u64 {
                bits & (0 $(| held.$n.as_ref().map_or(0, |loan| loan.1.word(word)))+)
            }
            fn item(held: &mut Self::Held, index: u32) -> Option<Self::Item<'_>> {
                Some(($(held.$n.as_ref().and_then(|loan| loan.1.get(index)),)+))
            }
            fn give(held: Self::Held, world: &mut World) {
                $(if let Some(loan) = held.$n { give_back(loan, world); })+
            }
        }
    )*};
}
tuples! {
    (A 0)
    (A 0, B 1)
    (A 0, B 1, C 2)
    (A 0, B 1, C 2, D 3)
    (A 0, B 1, C 2, D 3, E 4)
    (A 0, B 1, C 2, D 3, E 4, F 5)
    (A 0, B 1, C 2, D 3, E 4, F 5, G 6)
    (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7)
}

/// One type of component of a world, see [`World::reading`].
pub struct Reading<'w, T> {
    pub(crate) world: &'w World,
    pub(crate) column: Option<&'w Column<T>>,
}

impl<T> Clone for Reading<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Reading<'_, T> {}

impl<'w, T: Component> Reading<'w, T> {
    pub fn get(&self, entity: Entity) -> Option<&'w T> {
        self.column?.get(entity.index).filter(|_| self.world.contains(entity))
    }
    pub fn has(&self, entity: Entity) -> bool {
        self.get(entity).is_some()
    }
}
