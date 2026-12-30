use engine::models::{CatalogItem, LogEntry};
use leptos::prelude::*;

#[component]
pub fn LogForm(catalog: Vec<CatalogItem>, on_save: Callback<LogEntry>) -> impl IntoView {
    let search_query = RwSignal::new(String::new());
    let selected_item = RwSignal::new(None::<CatalogItem>);
    let quantity = RwSignal::new(String::new());
    let unit = RwSignal::new(String::new());
    let success = RwSignal::new(false);
    let loading = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let show_custom = RwSignal::new(false);
    let custom_name = RwSignal::new(String::new());
    let custom_category = RwSignal::new("Supplement".to_string());
    // Optional subjective effect rating (1-5); 0 = not rated (PWJ-style).
    let intensity = RwSignal::new(0u8);

    let filtered_catalog = move || {
        let q = search_query.get();
        if q.is_empty() {
            catalog.clone()
        } else {
            catalog
                .iter()
                .filter(|item| item.name.to_lowercase().contains(&q.to_lowercase()))
                .cloned()
                .collect()
        }
    };

    let handle_select = move |item: CatalogItem| {
        selected_item.set(Some(item.clone()));
        if let Some(dosage) = &item.dosage_range {
            quantity.set(dosage.min.to_string());
            unit.set(dosage.unit.clone());
        }
    };

    let handle_save = move |_| {
        loading.set(true);
        error.set(None);

        let mut entry = if let Some(item) = selected_item.get() {
            LogEntry {
                id: uuid::Uuid::new_v4(),
                user_id: "local-device".to_string(),
                item_type: item.category,
                item_id: None,
                name: item.name.clone(),
                quantity: quantity.get().parse().ok(),
                unit: Some(unit.get().clone()),
                route: None,
                timestamp: chrono::Utc::now(),
                stack_id: None,
                notes: None,
                acknowledged_interaction: false,
                custom_fields: None,
            }
        } else if show_custom.get() && !custom_name.get().is_empty() {
            let cat = custom_category.get();
            let item_type = match cat.as_str() {
                "medication" => engine::models::ItemType::Medication,
                "drug" => engine::models::ItemType::Drug,
                "food" => engine::models::ItemType::Food,
                "action" => engine::models::ItemType::Action,
                _ => engine::models::ItemType::Supplement,
            };
            LogEntry {
                id: uuid::Uuid::new_v4(),
                user_id: "local-device".to_string(),
                item_type,
                item_id: None,
                name: custom_name.get(),
                quantity: Some(1.0),
                unit: None,
                route: None,
                timestamp: chrono::Utc::now(),
                stack_id: None,
                notes: None,
                acknowledged_interaction: false,
                custom_fields: None,
            }
        } else {
            error.set(Some("Please select or create an item".to_string()));
            loading.set(false);
            return;
        };

        // Attach the optional effect rating before the entry is persisted.
        if intensity.get() > 0 {
            engine::usage::set_intensity(&mut entry, intensity.get());
        }

        // Call the callback (parent handles interaction checking)
        on_save.run(entry);

        success.set(true);
        selected_item.set(None);
        quantity.set(String::new());
        unit.set(String::new());
        search_query.set(String::new());
        intensity.set(0);
        set_timeout(
            move || {
                success.set(false);
            },
            std::time::Duration::from_millis(2000),
        );

        loading.set(false);
    };

    view! {
        <div class="log-form">
            <input
                type="text"
                placeholder="Search catalog..."
                on:input=move |e| {
                    search_query.set(event_target_value(&e));
                }
                class="search-input"
                aria-label="Search catalog"
            />

            <div class="catalog-list">
                {move || {
                    filtered_catalog().into_iter().map(|item| {
                        let name = item.name.clone();
                        let dosage_text = item.dosage_range.as_ref()
                            .map(|d| format!("{}-{} {}", d.min, d.max, d.unit))
                            .unwrap_or_else(|| "N/A".to_string());
                        let item_for_select = item.clone();
                        let name_for_class = name.clone();
                        let name_for_label = name.clone();

                        view! {
                            <button
                                type="button"
                                class=move || {
                                    let selected = name_for_class.clone();
                                    if selected_item.get().as_ref().map(|s| s.name == selected).unwrap_or(false) {
                                        "catalog-item selected"
                                    } else {
                                        "catalog-item"
                                    }
                                }
                                on:click=move |_| { handle_select(item_for_select.clone()) }
                                aria-label=format!("Select {}", name_for_label)
                            >
                                <span class="catalog-name">{name}</span>
                                <span class="catalog-dosage">{dosage_text}</span>
                            </button>
                        }
                    }).collect_view()
                }}
            </div>

            <button
                type="button"
                class="custom-item-btn"
                on:click=move |_| {
                    show_custom.update(|v| *v = !*v);
                }
            >
                "+ Add Custom Item"
            </button>

            <Show when=move || show_custom.get()>
                <div class="custom-item-form">
                    <input
                        type="text"
                        placeholder="Item name"
                        on:input=move |e| {
                            custom_name.set(event_target_value(&e));
                        }
                        aria-label="Custom item name"
                    />
                    <select
                        on:input=move |e| {
                            custom_category.set(event_target_value(&e));
                        }
                        aria-label="Custom item category"
                    >
                        <option value="Supplement">Supplement</option>
                        <option value="Medication">Medication</option>
                        <option value="Drug">Drug</option>
                        <option value="Food">Food</option>
                        <option value="Action">Action</option>
                    </select>
                    <button
                        type="button"
                        on:click=move |_| {
                            selected_item.set(None);
                            custom_name.set(String::new());
                            show_custom.set(false);
                        }
                    >"Cancel"</button>
                </div>
            </Show>

            <Show when=move || selected_item.get().is_some() || show_custom.get()>
                <div class="form-section">
                    <h3>"Log: " {move || selected_item.get().map(|i| i.name.clone()).unwrap_or_else(|| custom_name.get().clone())}</h3>
                    <div class="form-row">
                        <label for="quantity">"Quantity:"</label>
                        <input
                            id="quantity"
                            type="number"
                            value=move || quantity.get()
                            on:input=move |e| {
                                quantity.set(event_target_value(&e));
                            }
                            class="quantity-input"
                            aria-label="Quantity"
                        />
                    </div>
                    <div class="form-row">
                        <label for="unit">"Unit:"</label>
                        <input
                            id="unit"
                            type="text"
                            value=move || unit.get()
                            on:input=move |e| {
                                unit.set(event_target_value(&e));
                            }
                            class="unit-input"
                            aria-label="Unit"
                        />
                    </div>
                    <div class="form-row intensity-row">
                        <label>"Effect (optional):"</label>
                        <div class="rating-control" role="group" aria-label="Effect rating, 1 to 5">
                            {(1u8..=5)
                                .map(|n| {
                                    view! {
                                        <button
                                            type="button"
                                            class=move || {
                                                if intensity.get() >= n {
                                                    "rating-dot rated"
                                                } else {
                                                    "rating-dot"
                                                }
                                            }
                                            on:click=move |_| {
                                                intensity.set(if intensity.get() == n { 0 } else { n });
                                            }
                                            aria-label=format!("Rate effect {} of 5", n)
                                        >
                                            {format!("{}", n)}
                                        </button>
                                    }
                                })
                                .collect_view()}
                        </div>
                    </div>
                    <button
                        type="button"
                        class="save-button"
                        disabled=move || loading.get()
                        on:click=handle_save
                        aria-label="Save entry"
                    >
                        {move || if loading.get() { "Saving..." } else { "Save Entry" }}
                    </button>
                </div>
            </Show>

            <Show when=move || success.get()>
                <div class="toast success" role="alert">
                    "Logged successfully!"
                </div>
            </Show>

            <Show when=move || error.get().is_some()>
                <div class="toast error" role="alert">
                    {move || error.get()}
                </div>
            </Show>
        </div>
    }
}
