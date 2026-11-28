//! Pure focus and selection logic of a menu: inputs in, at most one event out.
//!
//! - `Up`/`Down` move the focus, wrapping around; the pointer focuses the row under it.
//! - `Left`/`Right` change the focused slider by one step (clamped to `[min, max]`) or cycle the
//!   focused choice; buttons ignore them.
//! - `Confirm` runs a button's action or advances a choice; a press does the same on the row
//!   under the pointer, and on a slider bar sets the value under the pointer.
//! - `Back` always produces [`MenuEvent::Back`].

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{ChoiceOption, Menu, MenuAction, MenuItem};
use crate::layout::ScreenSize;
use crate::value::{Value, ValueSource};

/// Which row of a menu has the focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub struct MenuState {
    /// Index of the focused item (clamped to the items when used).
    pub focus: usize,
}

/// One navigation input, from keyboard, gamepad or mouse (pointer in target pixels).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum MenuInput {
    /// Focus the previous row.
    Up,
    /// Focus the next row.
    Down,
    /// Decrease the focused slider or pick the previous option.
    Left,
    /// Increase the focused slider or pick the next option.
    Right,
    /// Activate the focused row.
    Confirm,
    /// Leave the menu screen.
    Back,
    /// The pointer moved to `(x, y)`.
    PointerMove {
        /// Horizontal position in pixels.
        x: f32,
        /// Vertical position in pixels.
        y: f32,
    },
    /// The primary button was pressed at `(x, y)`.
    PointerPress {
        /// Horizontal position in pixels.
        x: f32,
        /// Vertical position in pixels.
        y: f32,
    },
}

/// What the game has to do after an input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum MenuEvent {
    /// The setting `key` should take `value`.
    Changed {
        /// Key of the setting.
        key: String,
        /// New value.
        value: Value,
    },
    /// A button was activated.
    Action(MenuAction),
    /// The player asked to leave this menu screen.
    Back,
}

impl MenuState {
    /// Index of the focused item, or `None` for a menu without items.
    pub fn focus_index(&self, menu: &Menu) -> Option<usize> {
        let last = menu.items.len().checked_sub(1)?;
        Some(self.focus.min(last))
    }

    /// The focused item.
    pub fn focused<'m>(&self, menu: &'m Menu) -> Option<&'m MenuItem> {
        menu.items.get(self.focus_index(menu)?)
    }

    /// Moves the focus to the item `id`; false if the menu has no such item.
    pub fn focus_id(&mut self, menu: &Menu, id: &str) -> bool {
        match menu.item(id) {
            Some((index, _)) => {
                self.focus = index;
                true
            }
            None => false,
        }
    }

    /// Applies `input` to `menu`, reading current settings from `values`; `size` is the target
    /// the menu is drawn on (pointer inputs are hit-tested against its rows).
    pub fn handle(
        &mut self,
        menu: &Menu,
        input: MenuInput,
        values: &dyn ValueSource,
        size: ScreenSize,
    ) -> Option<MenuEvent> {
        if input == MenuInput::Back {
            return Some(MenuEvent::Back);
        }
        let focus = self.focus_index(menu)?;
        self.focus = focus;
        let count = menu.items.len();
        match input {
            MenuInput::Up => {
                self.focus = (focus + count - 1) % count;
                None
            }
            MenuInput::Down => {
                self.focus = (focus + 1) % count;
                None
            }
            MenuInput::Left => adjust(&menu.items[focus], Step::Previous, values),
            MenuInput::Right => adjust(&menu.items[focus], Step::Next, values),
            MenuInput::Confirm => confirm(&menu.items[focus], values),
            MenuInput::PointerMove { x, y } => {
                if let Some(row) = menu.geometry(size).row_at(x, y) {
                    self.focus = row;
                }
                None
            }
            MenuInput::PointerPress { x, y } => {
                let geometry = menu.geometry(size);
                let row = geometry.row_at(x, y)?;
                self.focus = row;
                match (&menu.items[row], geometry.bars[row]) {
                    (
                        MenuItem::Slider {
                            key,
                            min,
                            max,
                            step,
                            ..
                        },
                        Some(bar),
                    ) => {
                        if !(x >= bar.x0 as f32 && x < bar.x1 as f32) {
                            return None;
                        }
                        let t = f64::from((x - bar.x0 as f32) / bar.width().max(1) as f32);
                        let target = min + t.clamp(0.0, 1.0) * (max - min);
                        let old = slider_value(values, key, *min);
                        changed(key, old, snap_to_step(target, *min, *max, *step))
                    }
                    (item, _) => confirm(item, values),
                }
            }
            MenuInput::Back => Some(MenuEvent::Back),
        }
    }
}

#[derive(Clone, Copy)]
enum Step {
    Previous,
    Next,
}

fn adjust(item: &MenuItem, step: Step, values: &dyn ValueSource) -> Option<MenuEvent> {
    match item {
        MenuItem::Slider {
            key,
            min,
            max,
            step: size,
            ..
        } => {
            let old = slider_value(values, key, *min);
            let delta = match step {
                Step::Previous => -size,
                Step::Next => *size,
            };
            changed(key, old, snap_to_step(old + delta, *min, *max, *size))
        }
        MenuItem::Choice { key, options, .. } => cycle(key, options, step, values),
        MenuItem::Button { .. } => None,
    }
}

fn confirm(item: &MenuItem, values: &dyn ValueSource) -> Option<MenuEvent> {
    match item {
        MenuItem::Button { action, .. } => Some(MenuEvent::Action(action.clone())),
        MenuItem::Choice { key, options, .. } => cycle(key, options, Step::Next, values),
        MenuItem::Slider { .. } => None,
    }
}

/// The current number of a slider setting, or `min` when missing or not a finite number.
fn slider_value(values: &dyn ValueSource, key: &str, min: f64) -> f64 {
    values.number(key).filter(|v| v.is_finite()).unwrap_or(min)
}

fn changed(key: &str, old: f64, new: f64) -> Option<MenuEvent> {
    (new != old).then(|| MenuEvent::Changed {
        key: key.to_owned(),
        value: Value::Number(new),
    })
}

/// The option after (or before) the current one, wrapping; an unknown current value counts as
/// "before the first".
fn cycle(
    key: &str,
    options: &[ChoiceOption],
    step: Step,
    values: &dyn ValueSource,
) -> Option<MenuEvent> {
    let count = options.len();
    if count == 0 {
        return None;
    }
    let current = values.value(key);
    let index = current
        .as_ref()
        .and_then(|value| options.iter().position(|o| o.value() == *value));
    let next = match (index, step) {
        (Some(i), Step::Next) => (i + 1) % count,
        (Some(i), Step::Previous) => (i + count - 1) % count,
        (None, Step::Next) => 0,
        (None, Step::Previous) => count - 1,
    };
    (Some(next) != index).then(|| MenuEvent::Changed {
        key: key.to_owned(),
        value: options[next].value(),
    })
}

/// `value` moved to the nearest `min + k·step`, kept within `[min, max]` and rounded to the
/// decimals written in `min`, `max` and `step`, so 0.1 steps give 0.3 and not
/// 0.30000000000000004.
pub fn snap_to_step(value: f64, min: f64, max: f64, step: f64) -> f64 {
    let stepped = if step > 0.0 && step.is_finite() {
        min + ((value - min) / step).round() * step
    } else {
        value
    };
    let clamped = stepped.max(min).min(max);
    let decimals = decimals_of(step)
        .max(decimals_of(min))
        .max(decimals_of(max));
    let factor = 10f64.powi(decimals);
    let rounded = (clamped * factor).round() / factor;
    if rounded.is_finite() {
        rounded
    } else {
        clamped
    }
}

/// Number of decimals needed to write `x` exactly (at most 9).
fn decimals_of(x: f64) -> i32 {
    (0..9)
        .find(|&d| {
            let scaled = x * 10f64.powi(d);
            (scaled - scaled.round()).abs() <= 1e-9 * scaled.abs().max(1.0)
        })
        .unwrap_or(9)
}

#[cfg(test)]
mod tests {
    use super::{MenuEvent, MenuInput, MenuState, snap_to_step};
    use crate::layout::ScreenSize;
    use crate::menu::fixtures::settings_menu;
    use crate::menu::{MenuAction, MenuItem};
    use crate::value::{NoValues, Value, Values};

    const HD: ScreenSize = ScreenSize::new(1920, 1080);

    fn changed(key: &str, value: f64) -> Option<MenuEvent> {
        Some(MenuEvent::Changed {
            key: key.to_owned(),
            value: Value::Number(value),
        })
    }

    #[test]
    fn focus_wraps_around() {
        let menu = settings_menu();
        let mut state = MenuState::default();
        assert_eq!(state.handle(&menu, MenuInput::Up, &NoValues, HD), None);
        assert_eq!(state.focus, 2);
        state.handle(&menu, MenuInput::Down, &NoValues, HD);
        assert_eq!(state.focus, 0);
        state.handle(&menu, MenuInput::Down, &NoValues, HD);
        assert_eq!(state.focused(&menu).map(MenuItem::id), Some("frame_cap"));
        let mut stale = MenuState { focus: 99 };
        stale.handle(&menu, MenuInput::Down, &NoValues, HD);
        assert_eq!(
            stale.focus, 0,
            "out-of-range focus is clamped to the last item first"
        );
        assert!(state.focus_id(&menu, "back"));
        assert!(!state.focus_id(&menu, "nope"));
        assert_eq!(state.focus, 2);
    }

    #[test]
    fn sliders_step_clamp_and_snap() {
        let menu = settings_menu();
        let mut state = MenuState::default();
        let values = Values::new().with("settings.fov", 103.0);
        assert_eq!(
            state.handle(&menu, MenuInput::Right, &values, HD),
            changed("settings.fov", 104.0)
        );
        assert_eq!(
            state.handle(&menu, MenuInput::Left, &values, HD),
            changed("settings.fov", 102.0)
        );
        let at_max = Values::new().with("settings.fov", 130.0);
        assert_eq!(
            state.handle(&menu, MenuInput::Right, &at_max, HD),
            None,
            "clamped"
        );
        let off_grid = Values::new().with("settings.fov", 90.4);
        assert_eq!(
            state.handle(&menu, MenuInput::Right, &off_grid, HD),
            changed("settings.fov", 91.0)
        );
        assert_eq!(
            state.handle(&menu, MenuInput::Right, &NoValues, HD),
            changed("settings.fov", 61.0),
            "a missing value starts from min"
        );
        assert_eq!(state.handle(&menu, MenuInput::Confirm, &values, HD), None);
    }

    #[test]
    fn snapping_keeps_decimals_clean() {
        assert_eq!(snap_to_step(0.30000000000000004, 0.0, 1.0, 0.1), 0.3);
        assert_eq!(snap_to_step(0.05 + 7.0 * 0.05, 0.05, 10.0, 0.05), 0.4);
        assert_eq!(snap_to_step(0.72, 0.0, 1.0, 0.25), 0.75);
        assert_eq!(
            snap_to_step(1.2, 0.0, 1.0, 0.3),
            1.0,
            "max wins over the grid"
        );
        assert_eq!(snap_to_step(-5.0, 0.0, 100.0, 5.0), 0.0);
        assert_eq!(snap_to_step(0.37, 0.0, 0.35, 0.1), 0.35);
    }

    #[test]
    fn choices_cycle_and_buttons_act() {
        let menu = settings_menu();
        let mut state = MenuState { focus: 1 };
        let unlimited = Values::new().with("settings.frame_cap", 0.0);
        let capped = Some(MenuEvent::Changed {
            key: "settings.frame_cap".into(),
            value: Value::Number(240.0),
        });
        assert_eq!(
            state.handle(&menu, MenuInput::Right, &unlimited, HD),
            capped
        );
        assert_eq!(
            state.handle(&menu, MenuInput::Left, &unlimited, HD),
            capped,
            "wraps"
        );
        assert_eq!(
            state.handle(&menu, MenuInput::Confirm, &unlimited, HD),
            capped
        );
        let unknown = Values::new().with("settings.frame_cap", 165.0);
        assert_eq!(
            state.handle(&menu, MenuInput::Right, &unknown, HD),
            changed("settings.frame_cap", 0.0),
            "unknown values restart from the first option"
        );
        state.focus = 2;
        assert_eq!(
            state.handle(&menu, MenuInput::Confirm, &NoValues, HD),
            Some(MenuEvent::Action(MenuAction::Back))
        );
        assert_eq!(state.handle(&menu, MenuInput::Left, &NoValues, HD), None);
        assert_eq!(
            state.handle(&menu, MenuInput::Back, &NoValues, HD),
            Some(MenuEvent::Back)
        );
    }

    #[test]
    fn pointer_focuses_and_clicks() {
        let menu = settings_menu();
        let mut state = MenuState::default();
        // Rows at y 440..500, 510..570, 580..640; x 580..1340.
        assert_eq!(
            state.handle(
                &menu,
                MenuInput::PointerMove { x: 700.0, y: 600.0 },
                &NoValues,
                HD
            ),
            None
        );
        assert_eq!(state.focus, 2);
        state.handle(
            &menu,
            MenuInput::PointerMove { x: 10.0, y: 10.0 },
            &NoValues,
            HD,
        );
        assert_eq!(state.focus, 2, "outside every row: focus stays");
        assert_eq!(
            state.handle(
                &menu,
                MenuInput::PointerPress { x: 700.0, y: 620.0 },
                &NoValues,
                HD
            ),
            Some(MenuEvent::Action(MenuAction::Back))
        );
        // Slider bar at x 892..1166: the middle is 60 + 0.5·70 = 95.
        let values = Values::new().with("settings.fov", 103.0);
        assert_eq!(
            state.handle(
                &menu,
                MenuInput::PointerPress {
                    x: 1029.0,
                    y: 470.0
                },
                &values,
                HD
            ),
            changed("settings.fov", 95.0)
        );
        assert_eq!(state.focus, 0);
        assert_eq!(
            state.handle(
                &menu,
                MenuInput::PointerPress { x: 892.0, y: 450.0 },
                &values,
                HD
            ),
            changed("settings.fov", 60.0),
            "the whole row height of the bar span is clickable"
        );
        assert_eq!(
            state.handle(
                &menu,
                MenuInput::PointerPress { x: 600.0, y: 470.0 },
                &values,
                HD
            ),
            None,
            "the label part of a slider row does nothing"
        );
        assert_eq!(
            state.handle(
                &menu,
                MenuInput::PointerPress { x: 10.0, y: 10.0 },
                &values,
                HD
            ),
            None
        );
    }

    #[test]
    fn empty_menus_only_go_back() {
        let mut menu = settings_menu();
        menu.items.clear();
        let mut state = MenuState::default();
        assert_eq!(state.handle(&menu, MenuInput::Down, &NoValues, HD), None);
        assert_eq!(
            state.handle(&menu, MenuInput::Back, &NoValues, HD),
            Some(MenuEvent::Back)
        );
        assert_eq!(state.focused(&menu), None);
    }
}
