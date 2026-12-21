//! World editor. The existing session remains live until a new host has actually started.
use crate::scenario_ecology::{
    EcologyOptions, FieldMode, FounderMode, LayoutMode, LightMode, OxygenMode,
};
use crate::scenario_launch::PreparedScenarioLaunch;
use crate::scenario_shelf::{ScenarioShelf, ShelfItem, ShelfListing, validate_name};
use crate::*;
use input::{Edit, Field};
use recipe::{Ready, Recipe};

mod input;
mod recipe;
#[cfg(test)]
mod tests;
mod view;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Tab {
    #[default]
    World,
    Environment,
    Founders,
    Library,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Preview,
    Launch,
    Save,
    Copy,
}

#[derive(Clone, PartialEq, Eq)]
enum Prompt {
    Launch,
    Archive(usize),
    Switch(Pick),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pick {
    Template(ScenarioId),
    Trial(FounderMode),
    Saved(usize),
    New,
}

#[derive(Default)]
pub(crate) struct Workshop {
    pub(crate) visible: bool,
    pub(crate) focus_dialog: bool,
    dir: Option<PathBuf>,
    shelf: ShelfListing,
    page: Tab,
    show_all: bool,
    recipe: Option<Recipe>,
    name: String,
    edit: Option<Edit>,
    selected: Option<ShelfItem>,
    preview: Option<Ready>,
    dirty: bool,
    changed_source: bool,
    busy: bool,
    confirm: Option<Prompt>,
    status: Option<Result<String, String>>,
}

impl Workshop {
    #[cfg(test)]
    pub(crate) fn set_test_dir(&mut self, dir: PathBuf) {
        self.dir = Some(dir);
    }
    #[cfg(test)]
    pub(crate) fn is_busy(&self) -> bool {
        self.busy
    }
    fn shelf(&self) -> Result<ScenarioShelf, String> {
        let dir = match &self.dir {
            Some(dir) => dir.clone(),
            None => crate::data_dir::resolve_current_data_root()
                .map_err(|e| e.to_string())?
                .join("scenarios"),
        };
        Ok(ScenarioShelf::new(dir))
    }

    fn changed(&mut self) {
        self.preview = None;
        self.dirty = true;
        self.status = None;
        self.confirm = None;
    }
    fn clear_focus(&mut self) {
        self.edit = None;
        self.confirm = None;
        self.focus_dialog = true;
    }
    fn alter(&mut self, change: impl FnOnce(&mut Recipe)) {
        if self.busy {
            return;
        }
        self.clear_focus();
        if let Some(recipe) = self.recipe.as_mut() {
            change(recipe);
        }
        self.changed();
    }
}

fn say(lang: Language, ru: &'static str, en: &'static str) -> &'static str {
    if lang == Language::Ru { ru } else { en }
}

impl DesktopRuntime {
    fn studio_blocked(&self) -> bool {
        self.workshop.busy || self.pending_world_launch.is_some()
    }

    pub(crate) fn open_workshop(&mut self, library: bool, cx: &mut Context<Self>) {
        self.ui.open_overlay(Overlay::WorldWizard);
        self.workshop.visible = true;
        self.workshop.clear_focus();
        if self.studio_blocked() {
            cx.notify();
            return;
        }
        self.world_launch_error = None;
        if self.workshop.recipe.is_none() {
            let fresh = self.ui.wizard.step == WizardStep::Mode
                && self.ui.wizard.mode == GameMode::Genesis
                && self.ui.wizard.scenario == ScenarioId::GenesisPhototroph
                && self
                    .ui
                    .wizard
                    .draft
                    .matches_scenario(ScenarioId::GenesisPhototroph);
            let id = if fresh {
                ScenarioId::LivingStraits
            } else {
                self.ui.wizard.scenario
            };
            let mode = if fresh {
                GameMode::Ecosystem
            } else {
                self.ui.wizard.mode
            };
            let initial = Recipe::from_base(&self.scenario_catalog, id, mode).or_else(|_| {
                Recipe::from_base(&self.scenario_catalog, ScenarioId::LivingStraits, mode)
            });
            match initial {
                Ok(mut recipe) => {
                    if !fresh
                        && recipe.base == id.id()
                        && self
                            .scenario_catalog
                            .entry(id)
                            .and_then(|e| e.draft.as_ref())
                            .is_some_and(|d| d != &self.ui.wizard.draft)
                    {
                        recipe.draft = self.ui.wizard.draft.clone();
                    }
                    self.workshop.recipe = Some(recipe);
                }
                Err(message) => self.workshop.status = Some(Err(message)),
            }
        }
        if library {
            self.workshop.page = Tab::Library;
            self.refresh_shelf(None, cx);
        } else {
            self.workshop.page = Tab::World;
            if self.workshop.preview.is_none() && self.workshop.recipe.is_some() {
                self.studio_check(Action::Preview, cx);
            }
        }
        cx.notify();
    }

    fn studio_page(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.studio_blocked() {
            return;
        }
        self.workshop.clear_focus();
        self.workshop.page = tab;
        if tab == Tab::Library {
            self.refresh_shelf(None, cx);
        }
        cx.notify();
    }

    fn refresh_shelf(&mut self, archive: Option<usize>, cx: &mut Context<Self>) {
        if self.studio_blocked() {
            return;
        }
        let shelf = self.workshop.shelf();
        let item = archive.and_then(|i| self.workshop.shelf.items.get(i).cloned());
        let removed = item.clone();
        let task = cx.background_spawn(async move {
            let shelf = shelf?;
            if let Some(item) = item {
                shelf.remove(&item)?;
            }
            shelf.list()
        });
        self.workshop.busy = true;
        self.workshop.status = None;
        self.workshop.clear_focus();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |runtime, cx| {
                let editor = &mut runtime.workshop;
                editor.busy = false;
                match result {
                    Ok(list) => {
                        editor.shelf = list;
                        if let Some(item) = removed {
                            if editor.selected.as_ref() == Some(&item) {
                                editor.selected = None;
                                editor.dirty = true;
                            }
                            editor.status = Some(Ok(format!(
                                "«{}» · {}",
                                item.name,
                                say(runtime.ui.language, "в архиве", "archived")
                            )));
                        }
                    }
                    Err(e) => editor.status = Some(Err(e)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn studio_pick(&mut self, pick: Pick, cx: &mut Context<Self>) {
        if self.studio_blocked() {
            return;
        }
        if self.workshop.dirty && self.workshop.confirm != Some(Prompt::Switch(pick)) {
            self.workshop.confirm = Some(Prompt::Switch(pick));
            cx.notify();
            return;
        }
        let current_mode = self
            .workshop
            .recipe
            .as_ref()
            .and_then(|r| GameMode::from_id(&r.mode))
            .unwrap_or(self.ui.wizard.mode);
        let selected = if let Pick::Saved(i) = pick {
            self.workshop.shelf.items.get(i).cloned()
        } else {
            None
        };
        let result = match pick {
            Pick::New => Recipe::from_base(
                &self.scenario_catalog,
                ScenarioId::LivingStraits,
                GameMode::Ecosystem,
            ),
            Pick::Template(id) => Recipe::from_base(&self.scenario_catalog, id, current_mode),
            Pick::Trial(pair) => Recipe::pair(pair, current_mode),
            Pick::Saved(_) => selected
                .as_ref()
                .ok_or_else(|| "Сценарий недоступен".to_owned())
                .and_then(|item| Recipe::decode(&item.recipe).map(|p| p.0)),
        };
        self.workshop.clear_focus();
        match result {
            Ok(recipe) => {
                self.workshop.name = selected
                    .as_ref()
                    .map(|s| s.name.clone())
                    .unwrap_or_default();
                self.workshop.selected = selected;
                self.workshop.changed_source = false;
                self.workshop.recipe = Some(recipe);
                self.workshop.dirty = false;
                self.workshop.preview = None;
                self.workshop.page = if matches!(pick, Pick::Trial(_)) {
                    Tab::Founders
                } else {
                    Tab::World
                };
                self.workshop.show_all = false;
                self.studio_check(Action::Preview, cx);
            }
            Err(e) => self.workshop.status = Some(Err(e)),
        }
        cx.notify();
    }

    fn studio_check(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.studio_blocked() {
            return;
        }
        let Some(recipe) = self.workshop.recipe.clone() else {
            return;
        };
        let save = matches!(action, Action::Save | Action::Copy);
        let name = self.workshop.name.trim().to_owned();
        if save && let Err(error) = validate_name(&name) {
            self.workshop.status = Some(Err(error));
            cx.notify();
            return;
        }
        let previous = self.workshop.selected.clone();
        let shelf = self.workshop.shelf();
        let catalog = self.scenario_catalog.clone();
        let task = cx.background_spawn(async move {
            let ready = recipe.prepare(&catalog)?;
            let changed = previous
                .as_ref()
                .and_then(|it| Recipe::decode(&it.recipe).ok())
                .is_some_and(|(original, expected)| original == recipe && ready.digest != expected);
            let saved = if save {
                let shelf = shelf?;
                let data = recipe.encode(&ready.digest)?;
                Some(match (&previous, action) {
                    (Some(old), Action::Save) => shelf.replace(old, &name, &data)?,
                    _ => shelf.save(&name, &data)?,
                })
            } else {
                None
            };
            Ok::<_, String>((ready, saved, changed))
        });
        self.workshop.busy = true;
        self.workshop.clear_focus();
        self.workshop.status = None;
        self.workshop.preview = None;
        self.world_launch_error = None;
        cx.spawn(async move |this,cx|{
            let result=task.await;
            let _=this.update(cx,|runtime,cx|{
                let lang=runtime.ui.language;
                let editor=&mut runtime.workshop;
                editor.busy=false;
                match result {
                    Ok((ready,item,changed))=>{
                        editor.changed_source |= changed;
                        editor.preview=Some(ready);
                        if let Some(item)=item {
                            editor.name=item.name.clone();
                            editor.selected=Some(item);
                            editor.dirty=false;
                            editor.changed_source=false;
                            editor.status=Some(Ok(format!("{} «{}»",say(lang,"Сохранено","Saved"),editor.name)));
                        }else if editor.changed_source{
                            editor.status=Some(Err(say(lang,"Шаблон или геном обновлён. Проверьте карту и сохраните обновлённый вариант перед запуском.","Template or genome changed. Review the map and save this revision before launch.").into()));
                        }else if action==Action::Launch{
                            editor.confirm=Some(Prompt::Launch);
                        }
                    }
                    Err(error)=>editor.status=Some(Err(error)),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn studio_accept(&mut self, cx: &mut Context<Self>) {
        if self.studio_blocked() {
            return;
        }
        match self.workshop.confirm.clone() {
            Some(Prompt::Archive(i)) => self.refresh_shelf(Some(i), cx),
            Some(Prompt::Switch(pick)) => self.studio_pick(pick, cx),
            Some(Prompt::Launch) => {
                self.workshop.clear_focus();
                if let Some(ready) = &self.workshop.preview {
                    self.start_studio_world(ready.plan.clone(), cx);
                }
            }
            None => {}
        }
        cx.notify();
    }
}
