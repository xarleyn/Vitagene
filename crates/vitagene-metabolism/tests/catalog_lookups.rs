//! Exhaustive comparison with the original definition-based lookup rules.

use vitagene_metabolism::{
    FlowSite, MetabolicError, MetabolismConfig, Q_RAW, ReactionCatalog, ReactionDef, ResourceKind,
    StoichTerm, default_v1_defs,
};

fn scan(
    catalog: &ReactionCatalog,
    from: Option<ResourceKind>,
    output: ResourceKind,
) -> Result<u8, MetabolicError> {
    let mut found = None;
    for reaction in catalog.reactions() {
        if !reaction.cell_executable
            || !reaction.outputs.iter().any(|term| term.resource == output)
            || from.is_some_and(|input| !reaction.inputs.iter().any(|term| term.resource == input))
        {
            continue;
        }
        if found.is_some() {
            return Err(MetabolicError::AmbiguousReaction {
                from,
                to: from.map(|_| output),
                product: from.is_none().then_some(output),
            });
        }
        found = Some(reaction.id);
    }
    found.ok_or(match from {
        Some(from) => MetabolicError::UnknownConversion { from, to: output },
        None => MetabolicError::UnknownSynthesis { product: output },
    })
}

fn compare_all_lookups(catalog: &ReactionCatalog) {
    for to in ResourceKind::ALL {
        assert_eq!(
            catalog.find_synthesis(to),
            scan(catalog, None, to),
            "product={to:?}"
        );
        for from in ResourceKind::ALL {
            assert_eq!(
                catalog.find_conversion(from, to),
                scan(catalog, Some(from), to),
                "from={from:?} to={to:?}"
            );
        }
    }
}

#[test]
fn shared_default_matches_fresh_definitions_for_every_lookup() {
    let first = ReactionCatalog::default_v1();
    let second = ReactionCatalog::default_v1();
    assert!(std::ptr::eq(first.reactions(), second.reactions()));
    assert_eq!(first.reactions(), default_v1_defs().as_slice());
    compare_all_lookups(&first);
}

#[test]
fn custom_catalog_handles_multiple_terms_extreme_ids_and_ambiguous_pairs() {
    use ResourceKind::{Biomass, Fuel, Membrane, Toxin};

    let config = MetabolismConfig::default();
    let half = |resource| StoichTerm::new(resource, Q_RAW / 2, FlowSite::Cell);
    // Both sides carry 1q and 48u of potential. Neither output is ambiguous
    // until a second cell-executable reaction makes that same product.
    let compound = ReactionDef::new(
        u8::MAX,
        "compound",
        vec![half(Toxin), half(Fuel)],
        vec![half(Membrane), half(Biomass)],
        0,
        0,
        0,
        true,
    );
    let mut environment = compound.clone();
    environment.id = 7;
    environment.cell_executable = false;
    let mut defs = vec![compound, environment, default_v1_defs()[0].clone()];
    let unique = ReactionCatalog::from_defs(defs.clone(), vec![u8::MAX, 0], &config).unwrap();
    compare_all_lookups(&unique);
    assert_eq!(unique.find_synthesis(Fuel), Ok(0));
    assert_eq!(unique.find_synthesis(Biomass), Ok(u8::MAX));
    assert_eq!(unique.find_conversion(Toxin, Membrane), Ok(u8::MAX));

    let mut other = default_v1_defs()[3].clone();
    other.id = 254;
    defs.push(other.clone());
    other.id = 1;
    defs.push(other);
    let ambiguous = ReactionCatalog::from_defs(defs, vec![254, 0, u8::MAX, 1], &config).unwrap();
    compare_all_lookups(&ambiguous);
    assert_eq!(ambiguous.find_conversion(Toxin, Biomass), Ok(u8::MAX));
    assert_eq!(
        ambiguous.find_conversion(Fuel, Biomass),
        Err(MetabolicError::AmbiguousReaction {
            from: Some(Fuel),
            to: Some(Biomass),
            product: None,
        })
    );
    assert_eq!(unique.find_conversion(Fuel, Biomass), Ok(u8::MAX));
}

#[test]
fn environment_only_catalog_has_no_cell_reactions() {
    let config = MetabolismConfig::default();
    let environment = default_v1_defs()[7].clone();
    let catalog = ReactionCatalog::from_defs(vec![environment], vec![], &config).unwrap();
    compare_all_lookups(&catalog);
}
