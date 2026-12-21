use super::*;
use ConfigField::{
    Height, InitialCells, Light, MutationRate, Nutrients, Seed, Temperature, Toxins, Width,
};
use gpui::{fill, point};

fn heading(text: impl Into<SharedString>) -> Div {
    div()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(TEXT))
        .child(text.into())
}
fn help(text: impl Into<SharedString>) -> Div {
    div().text_xs().text_color(rgb(MUTED)).child(text.into())
}
fn row() -> Div {
    div().flex().flex_wrap().items_center().gap_1()
}
fn stack() -> Div {
    div().flex().flex_col().gap_2().min_w_0()
}
fn band() -> Div {
    stack()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(rgb(LINE))
        .bg(rgb(0x0A141E))
}

fn title(id: ScenarioId, lang: Language) -> String {
    match id {
        ScenarioId::GenesisPhototroph => say(lang, "Первый фототроф", "First phototroph").into(),
        ScenarioId::DarkStarvation => say(lang, "Голод во тьме", "Dark starvation").into(),
        ScenarioId::S1LightGradient => say(lang, "Градиент света", "Light gradient").into(),
        ScenarioId::S1LightGradientG1 => {
            say(lang, "Градиент света · G1", "Light gradient · G1").into()
        }
        ScenarioId::S2PatchyNutrients => say(lang, "Пятна питания", "Nutrient patches").into(),
        ScenarioId::S2UniformControl => say(lang, "Равномерное питание", "Uniform food").into(),
        ScenarioId::S3PeriodicStress => say(lang, "Периодический стресс", "Periodic stress").into(),
        ScenarioId::S4PredationDetritus => {
            say(lang, "Охота и детрит", "Predation and detritus").into()
        }
        ScenarioId::S5ParasitismTransfer => say(lang, "Паразитизм", "Parasitism").into(),
        ScenarioId::S6MutualismCrossfeeding => {
            say(lang, "Взаимное питание", "Cross-feeding").into()
        }
        ScenarioId::S7ToxinInhibition => {
            say(lang, "Подавление токсином", "Toxin inhibition").into()
        }
        ScenarioId::S8SeasonalClosedCycle => say(lang, "Замкнутый цикл", "Closed cycle").into(),
        ScenarioId::S9FamilyPredation => say(lang, "Семейная охота", "Family hunting").into(),
        ScenarioId::S10SwarmCohesion => say(lang, "Сплочённость стаи", "Swarm cohesion").into(),
        ScenarioId::S11GreenBeard => say(lang, "Зелёная борода", "Green beard").into(),
        _ => tr(lang, &id.description_key().replace(".desc", ".title")),
    }
}

fn base_name(recipe: &Recipe, lang: Language) -> String {
    if recipe.trial {
        return say(lang, "Парный опыт", "Paired trial").into();
    }
    ScenarioId::from_id(&recipe.base).map_or_else(|| recipe.base.clone(), |id| title(id, lang))
}

fn chart(map: Arc<recipe::Chart>) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            window.paint_quad(fill(bounds, rgb(0x07121F)));
            let aw = bounds.size.width.as_f32();
            let ah = bounds.size.height.as_f32();
            let scale = (aw / map.width as f32).min(ah / map.height as f32);
            if scale <= 0.0 {
                return;
            }
            let (w, h) = (scale * map.width as f32, scale * map.height as f32);
            let x = bounds.origin.x.as_f32() + (aw - w) * 0.5;
            let y = bounds.origin.y.as_f32() + (ah - h) * 0.5;
            let (dx, dy) = (w / map.columns as f32, h / map.rows as f32);
            // Merge same-colour horizontal runs before sending quads to GPUI.
            for (v, tiles) in map.tiles.chunks(map.columns as usize).enumerate() {
                let mut u = 0;
                while u < tiles.len() {
                    let first = u;
                    let sample = tiles[u];
                    while u < tiles.len() && tiles[u] == sample {
                        u += 1;
                    }
                    let (rock, n, t, l) = sample;
                    let color = if rock {
                        0x63798A
                    } else {
                        let red = 6 + u32::from(t) / 2;
                        let green = 21 + u32::from(n) / 4 + u32::from(l) / 16;
                        let blue = 38 + u32::from(n) / 7 + u32::from(t) / 4;
                        red << 16 | green << 8 | blue
                    };
                    let origin = point(px(x + first as f32 * dx), px(y + v as f32 * dy));
                    window.paint_quad(fill(
                        Bounds::new(
                            origin,
                            size(px((u - first) as f32 * dx + 0.12), px(dy + 0.12)),
                        ),
                        rgb(color),
                    ));
                }
            }
            let palette = [0xFAE79C, 0x89F8F1, 0xCEBAFF, 0xFFA878, 0x9DEB9E, 0xF5FFF8];
            let r = if map.total <= 32 {
                3.0
            } else if map.total <= 256 {
                1.8
            } else {
                1.1
            };
            for &(u, v, g) in &map.cells {
                let origin = point(px(x + u * w - r), px(y + v * h - r));
                window.paint_quad(
                    fill(
                        Bounds::new(origin, size(px(2.0 * r), px(2.0 * r))),
                        rgb(palette[g as usize % palette.len()]),
                    )
                    .corner_radii(px(r)),
                );
            }
        },
    )
    .w_full()
    .h(px(208.0))
    .flex_shrink_0()
}

impl DesktopRuntime {
    fn studio_field(
        &self,
        field: Field,
        label: &'static str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = format!("workshop-field-{field:?}");
        let active = self.workshop.edit.as_ref().filter(|e| e.field == field);
        let handle = a11y_ui::a11y_focus_handle(cx, id.clone(), a11y_ui::ControlKind::Row);
        let focus = handle.clone();
        let value = field.display(&self.workshop);
        let shown = match active {
            Some(e) if !e.select => format!("{}│{}", &value[..e.cursor], &value[e.cursor..]),
            _ if value.is_empty() => {
                say(self.ui.language, "Введите значение", "Enter value").to_string()
            }
            _ => value.clone(),
        };
        let row = div()
            .id(SharedString::from(id.clone()))
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .px_2()
            .py_1()
            .border_1()
            .rounded_sm()
            .min_w_0()
            .cursor_pointer()
            .border_color(rgb(if active.is_some() { CYAN } else { LINE }))
            .bg(rgb(0x08131E))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                // GPUI also synthesizes a click on Space key-up. Once the
                // field is editing, a space is already part of its text.
                if this.studio_blocked()
                    || (event.is_keyboard()
                        && this
                            .workshop
                            .edit
                            .as_ref()
                            .is_some_and(|e| e.field == field))
                {
                    return;
                }
                window.focus(&focus, cx);
                Edit::begin(&mut this.workshop, field);
                cx.notify();
            }))
            .child(help(label).flex_shrink_0())
            .child(
                div()
                    .truncate()
                    .min_w_0()
                    .text_sm()
                    .text_color(rgb(if value.is_empty() { MUTED } else { TEXT }))
                    .when(active.is_some_and(|e| e.select), |d| d.bg(rgb(0x23546B)))
                    .child(shown),
            );
        a11y_ui::a11y_style_control(row, &handle, &id, gpui::Role::TextInput, label)
            .aria_value(value)
    }

    fn studio_map(&self, cx: &mut Context<Self>) -> Div {
        let l = self.ui.language;
        let w = &self.workshop;
        let mut pane = band().child(heading(say(l, "Карта на старте", "Starting map")));
        if let Some(ready) = &w.preview {
            let map = &ready.map;
            pane=pane.child(chart(map.clone()))
                .child(help(say(l,"Зелёный — питание, розовый — токсины, серый — рифы. Точки показывают основателей.","Green shows food, pink shows toxins and grey shows reefs. Dots mark founders.")))
                .child(Self::metric_row(say(l,"Размер","Grid"),format!("{} × {}",map.width,map.height)))
                .child(Self::metric_row(say(l,"Клетки / геномы","Cells / genomes"),format!("{} / {}",map.total,map.variants)))
                .child(Self::metric_row(say(l,"Правила","Rules"),(ready.plan.config.ruleset as u32).to_string()))
                .child(Self::metric_row(say(l,"Хеш старта","Initial hash"),ready.hash[..12].to_owned()));
            if map.cells.len() < map.total || map.width != map.columns || map.height != map.rows {
                pane = pane.child(help(say(
                    l,
                    "Большая карта показана с прореживанием.",
                    "Large maps are sampled.",
                )));
            }
        } else {
            pane = pane.child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(120.0))
                    .bg(rgb(0x07121F))
                    .child(help(if w.busy {
                        say(l, "Готовим мир…", "Preparing world…")
                    } else {
                        say(l, "Проверьте новые условия", "Check the edited setup")
                    })),
            );
        }
        pane.child(Self::compact_button(
            "workshop-preview",
            say(l, "Проверить и обновить карту", "Validate and update map"),
            false,
            CYAN,
            cx,
            |this, _, cx| this.studio_check(Action::Preview, cx),
        ))
    }

    fn studio_world(&self, recipe: &Recipe, cx: &mut Context<Self>) -> Div {
        let l = self.ui.language;
        let mut templates = row();
        let mut order = vec![
            ScenarioId::LivingStraits,
            ScenarioId::TidalArchipelago,
            ScenarioId::GuardedLagoon,
            ScenarioId::BreathingLagoon,
            ScenarioId::FilterGarden,
            ScenarioId::GenesisPhototroph,
        ];
        if self.workshop.show_all {
            for id in ScenarioId::ALL {
                if !order.contains(&id) {
                    order.push(id);
                }
            }
        }
        for id in order {
            let selected = !recipe.trial && id.id() == recipe.base;
            templates = templates.child(Self::compact_button_with_hint(
                format!("workshop-template-{}", id.id()),
                title(id, l),
                tr(l, id.description_key()),
                selected,
                TEAL,
                cx,
                move |this, _, cx| this.studio_pick(Pick::Template(id), cx),
            ));
        }
        templates = templates.child(Self::compact_button(
            "workshop-more",
            if self.workshop.show_all {
                say(l, "Свернуть", "Show fewer")
            } else {
                say(l, "Все шаблоны", "All templates")
            },
            false,
            CYAN,
            cx,
            |this, _, cx| {
                this.workshop.show_all = !this.workshop.show_all;
                cx.notify();
            },
        ));
        let mut sizes = row();
        for n in [32, 64, 96, 128, 192, 256] {
            let selected = recipe.draft.world_width_cells == n.to_string()
                && recipe.draft.world_height_cells == n.to_string();
            sizes = sizes.child(Self::compact_button(
                format!("workshop-size-{n}"),
                format!("{n} × {n}"),
                selected,
                CYAN,
                cx,
                move |this, _, cx| {
                    this.workshop.alter(|r| {
                        r.draft.world_width_cells = n.to_string();
                        r.draft.world_height_cells = n.to_string();
                    });
                    cx.notify();
                },
            ));
        }
        stack().child(heading(say(l,"Основы мира","Templates"))).child(templates)
            .child(heading(say(l,"Размер и заселение","Size and population"))).child(sizes)
            .child(self.studio_field(Field::Value(Width),say(l,"Ширина","Width"),cx))
            .child(self.studio_field(Field::Value(Height),say(l,"Высота","Height"),cx))
            .child(self.studio_field(Field::Value(Seed),say(l,"Зерно мира","Seed"),cx))
            .child(self.studio_field(Field::Value(InitialCells),say(l,"Основатели","Founders"),cx))
            .child(help(say(l,"Нажмите на значение и напечатайте новое. Зерно позволяет повторить старт. Для четырёх отмелей нужны подходящие размеры и число клеток.","Click a value to replace it. The seed reproduces the start. Four shoals require compatible dimensions and counts.")))
            .child(heading(say(l,"Три опыта на двух клетках","Two-cell experiments")))
            .child(row().children([
                (FounderMode::NightPair,say(l,"Ночной запас","Night reserve")),
                (FounderMode::FinPair,say(l,"Цена движения","Cost of movement")),
                (FounderMode::ShellPair,say(l,"Ремонт оболочки","Membrane repair")),
            ].into_iter().map(|(pair,label)|Self::compact_button(format!("workshop-pair-{pair:?}"),label,
                recipe.trial&&recipe.ecology.founders==pair,TEAL,cx,move|this,_,cx|this.studio_pick(Pick::Trial(pair),cx)))))
    }

    fn studio_ecology(&self, recipe: &Recipe, cx: &mut Context<Self>) -> Div {
        let l = self.ui.language;
        let e = recipe.ecology;
        let mut body = stack();
        macro_rules! group {
            ($kind:ident,$field:ident,$ru:literal,$en:literal) => {
                body = body.child(heading(say(l, $ru, $en))).child(row().children(
                    $kind::ALL.into_iter().map(|opt| {
                        Self::compact_button(
                            format!("workshop-{}-{opt:?}", stringify!($field)),
                            opt.label(l),
                            opt == e.$field,
                            CYAN,
                            cx,
                            move |this, _, cx| {
                                this.workshop.alter(|r| r.ecology.$field = opt);
                                cx.notify();
                            },
                        )
                    }),
                ));
            };
        }
        if self.workshop.page == Tab::Environment {
            group!(LightMode, light, "Освещение", "Lighting");
            body = body.child(self.studio_field(
                Field::Value(Light),
                say(l, "Свет днём · 0–1", "Daylight · 0–1"),
                cx,
            ));
            group!(FieldMode, nutrients, "Питание", "Food");
            body = body.child(self.studio_field(
                Field::Value(Nutrients),
                say(l, "Запас питания", "Nutrients"),
                cx,
            ));
            group!(FieldMode, toxins, "Загрязнение", "Pollution");
            body = body
                .child(self.studio_field(
                    Field::Value(Toxins),
                    say(l, "Уровень токсина", "Toxin level"),
                    cx,
                ))
                .child(self.studio_field(
                    Field::Value(Temperature),
                    say(l, "Температура", "Temperature"),
                    cx,
                ));
            group!(OxygenMode, oxygen, "Кислород", "Oxygen");
            body=body.child(help(say(l,"Для пятен задаётся уровень внутри, для цикла — верхний уровень. На ранних правилах кислород статичный.","Patch values apply inside patches. Cycles use their high level. Oxygen is static on early rules.")));
        } else {
            group!(
                FounderMode,
                founders,
                "Стартовые геномы",
                "Starting genomes"
            );
            body = body.child(band().child(help(e.hint(l))));
            group!(LayoutMode, layout, "Расстановка", "Placement");
            body = body
                .child(self.studio_field(
                    Field::Value(InitialCells),
                    say(l, "Основатели", "Founders"),
                    cx,
                ))
                .child(heading(say(l, "Наследование", "Inheritance")))
                .child(Self::compact_button(
                    "workshop-mutation",
                    if recipe.draft.mutation_enabled {
                        say(l, "Мутации включены", "Mutations on")
                    } else {
                        say(l, "Мутации выключены", "Mutations off")
                    },
                    recipe.draft.mutation_enabled,
                    TEAL,
                    cx,
                    |this, _, cx| {
                        this.workshop
                            .alter(|r| r.draft.mutation_enabled = !r.draft.mutation_enabled);
                        cx.notify();
                    },
                ));
            body = body.child(self.studio_field(
                Field::Value(MutationRate),
                say(l, "Вероятность мутации, %", "Mutation chance, %"),
                cx,
            ));
        }
        body
    }
}

impl DesktopRuntime {
    fn studio_library(&self, cx: &mut Context<Self>) -> Div {
        let l = self.ui.language;
        let w = &self.workshop;
        let mut pane=stack().child(row()
            .child(Self::compact_button("workshop-new",say(l,"Новый сценарий","New scenario"),true,TEAL,cx,
                |this,_,cx|this.studio_pick(Pick::New,cx)))
            .child(Self::compact_button("workshop-reload",say(l,"Обновить список","Refresh"),false,CYAN,cx,
                |this,_,cx|this.refresh_shelf(None,cx))))
            .child(help(say(l,"Откройте сценарий, чтобы изменить условия или запустить новый мир с первого такта. Для продолжения партии используйте сохранения.","Open a setup to edit it or start again. To resume a game, use checkpoints.")));
        if !w.busy && w.shelf.items.is_empty() {
            pane = pane.child(
                band()
                    .child(heading(say(
                        l,
                        "Здесь появятся ваши миры",
                        "Your worlds will appear here",
                    )))
                    .child(help(say(
                        l,
                        "Выберите основу, задайте имя и нажмите «Сохранить».",
                        "Choose a template, enter a name and click Save.",
                    ))),
            );
        }
        for (index, item) in w.shelf.items.iter().enumerate() {
            let detail = Recipe::decode(&item.recipe).map(|(r, _)| {
                format!(
                    "{}  ·  {} × {}  ·  {} {}  ·  {}",
                    base_name(&r, l),
                    r.draft.world_width_cells,
                    r.draft.world_height_cells,
                    r.draft.initial_cells,
                    say(l, "клеток", "cells"),
                    r.ecology.founders.label(l)
                )
            });
            let active = w.selected.as_ref() == Some(item);
            let mut actions = row();
            if detail.is_ok() {
                actions = actions.child(Self::compact_button(
                    format!("workshop-load-{index}"),
                    say(l, "Открыть", "Open"),
                    active,
                    TEAL,
                    cx,
                    move |this, _, cx| this.studio_pick(Pick::Saved(index), cx),
                ));
            }
            actions = actions.child(Self::compact_button(
                format!("workshop-archive-{index}"),
                say(l, "В архив", "Archive"),
                false,
                AMBER,
                cx,
                move |this, _, cx| {
                    if !this.studio_blocked() {
                        this.workshop.confirm = Some(Prompt::Archive(index));
                        cx.notify();
                    }
                },
            ));
            pane = pane.child(
                band()
                    .child(
                        row()
                            .justify_between()
                            .child(heading(item.name.clone()).min_w_0().truncate())
                            .child(actions),
                    )
                    .child(match detail {
                        Ok(text) => help(text),
                        Err(text) => help(text).text_color(rgb(AMBER)),
                    }),
            );
        }
        for warning in &w.shelf.warnings {
            pane = pane.child(help(warning.clone()).text_color(rgb(AMBER)));
        }
        pane
    }

    pub(crate) fn workshop_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let l = self.ui.language;
        let w = &self.workshop;
        let busy = self.studio_blocked();
        let library = w.page == Tab::Library;
        let tabs = row().children(
            [
                (Tab::World, say(l, "Мир", "World")),
                (Tab::Environment, say(l, "Среда", "Habitat")),
                (Tab::Founders, say(l, "Заселение", "Founders")),
                (Tab::Library, say(l, "Мои сценарии", "My scenarios")),
            ]
            .into_iter()
            .map(|(tab, label)| {
                Self::compact_button(
                    format!("workshop-tab-{}", tab as u8),
                    label,
                    tab == w.page,
                    CYAN,
                    cx,
                    move |this, _, cx| this.studio_page(tab, cx),
                )
            }),
        );
        let header = row()
            .justify_between()
            .child(heading(say(l, "Редактор миров", "World editor")).text_color(rgb(TEAL)))
            .child(tabs)
            .child(
                row()
                    .child(Self::compact_button(
                        "workshop-back",
                        say(l, "К мастеру", "Wizard"),
                        false,
                        CYAN,
                        cx,
                        |this, _, cx| {
                            if !this.studio_blocked() {
                                this.workshop.visible = false;
                                this.workshop.clear_focus();
                                cx.notify();
                            }
                        },
                    ))
                    .child(Self::compact_button(
                        "workshop-close",
                        tr(l, "wizard.close"),
                        false,
                        AMBER,
                        cx,
                        |this, _, cx| {
                            if !this.studio_blocked() {
                                this.workshop.visible = false;
                                this.close_overlay(cx);
                            }
                        },
                    )),
            );
        let mut body = stack().p_1();
        if library {
            body = body.child(self.studio_library(cx));
        } else if let Some(recipe) = &w.recipe {
            let form = match w.page {
                Tab::World => self.studio_world(recipe, cx),
                _ => self.studio_ecology(recipe, cx),
            };
            let details = stack()
                .w(px(286.0))
                .max_w_full()
                .flex_shrink_0()
                .child(self.studio_map(cx))
                .child(help(format!(
                    "{}  ·  {}",
                    base_name(recipe, l),
                    recipe.ecology.founders.label(l)
                )))
                .child(help(say(
                    l,
                    "Яркость цветов относительная. Карта строится по первому кадру нового мира.",
                    "Colours are relative. The preview uses the new world's first frame.",
                )));
            body = body
                .child(self.studio_field(
                    Field::Name,
                    say(l, "Название сценария", "Scenario name"),
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_3()
                        .child(form.flex_1().min_w(px(310.)).max_w_full())
                        .child(details),
                );
        } else {
            body = body.child(Self::compact_button(
                "workshop-recover",
                say(l, "Создать мир", "Create world"),
                true,
                TEAL,
                cx,
                |this, _, cx| this.studio_pick(Pick::New, cx),
            ));
        }

        let mut footer = stack()
            .border_t_1()
            .border_color(rgb(LINE))
            .pt_2()
            .flex_shrink_0();
        if busy {
            footer = footer.child(help(say(l, "Подготовка…", "Preparing…")).text_color(rgb(CYAN)));
        } else if let Some(ref prompt) = w.confirm {
            let (summary,accept)=match prompt{
                Prompt::Launch=>(say(l,"Текущая сессия будет заменена. Несохранённый прогресс пропадёт. Новый мир откроется на паузе.","The new world will replace this session. Unsaved progress will be lost. The new world starts paused.").to_owned(),say(l,"Запустить новый мир","Start new world")),
                Prompt::Switch(_)=>(say(l,"Заменить несохранённый черновик?","Replace the unsaved draft?").to_owned(),say(l,"Заменить","Replace")),
                Prompt::Archive(i)=>(format!("{} «{}»?",say(l,"Перенести в архив","Archive"),w.shelf.items.get(*i).map(|s|s.name.as_str()).unwrap_or_default()),say(l,"Перенести","Archive")),
            };
            footer = footer.child(help(summary).text_color(rgb(AMBER))).child(
                row()
                    .child(Self::compact_button(
                        "workshop-accept",
                        accept,
                        true,
                        TEAL,
                        cx,
                        |this, _, cx| this.studio_accept(cx),
                    ))
                    .child(Self::compact_button(
                        "workshop-cancel",
                        say(l, "Отмена", "Cancel"),
                        false,
                        CYAN,
                        cx,
                        |this, _, cx| {
                            this.workshop.confirm = None;
                            cx.notify();
                        },
                    )),
            );
        } else {
            if let Some(error) = self.launch_error_text(l) {
                footer = footer.child(help(error).text_color(rgb(AMBER)));
            } else if let Some(ref status) = w.status {
                let (msg, color) = match status {
                    Ok(s) => (s, TEAL),
                    Err(e) => (e, AMBER),
                };
                footer = footer
                    .child(help(msg.chars().take(360).collect::<String>()).text_color(rgb(color)));
            }
            if !library && w.recipe.is_some() {
                let mut actions = row().child(Self::compact_button(
                    "workshop-save",
                    if w.selected.is_some() {
                        say(l, "Сохранить изменения", "Save changes")
                    } else {
                        say(l, "Сохранить", "Save")
                    },
                    false,
                    CYAN,
                    cx,
                    |this, _, cx| this.studio_check(Action::Save, cx),
                ));
                if w.selected.is_some() {
                    actions = actions.child(Self::compact_button_with_hint(
                        "workshop-copy",
                        say(l, "Сохранить копию", "Save copy"),
                        say(l, "Задайте другое название", "Enter a different name"),
                        false,
                        CYAN,
                        cx,
                        |this, _, cx| this.studio_check(Action::Copy, cx),
                    ));
                }
                actions = actions.child(Self::compact_button(
                    "workshop-launch",
                    say(l, "Запустить…", "Launch…"),
                    true,
                    TEAL,
                    cx,
                    |this, _, cx| this.studio_check(Action::Launch, cx),
                ));
                footer = footer.child(
                    row()
                        .justify_between()
                        .child(help(if w.dirty {
                            say(l, "Есть изменения · Ctrl + S", "Unsaved · Ctrl + S")
                        } else {
                            say(
                                l,
                                "Сценарий задаёт стартовые условия.",
                                "A scenario defines the initial conditions.",
                            )
                        }))
                        .child(actions),
                );
            }
        }
        let card = div()
            .id("world-workshop")
            .role(gpui::Role::Dialog)
            .aria_label(say(l, "Редактор миров", "World editor"))
            .w(relative(0.9))
            .max_w(px(self.metrics().scaled(1080.0)))
            .h(relative(0.90))
            .max_h(px(self.metrics().scaled(800.0)))
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded_md()
            .border_1()
            .border_color(rgb(TEAL))
            .bg(rgb(PANEL))
            .overflow_hidden()
            .child(header.flex_shrink_0())
            .child(
                div()
                    .id(SharedString::from(format!(
                        "workshop-content-{}",
                        w.page as u8
                    )))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(body),
            )
            .child(footer);
        self.modal_backdrop(cx, card, |this, cx| {
            if !this.studio_blocked() {
                this.workshop.visible = false;
                this.close_overlay(cx);
            }
        })
    }
}
