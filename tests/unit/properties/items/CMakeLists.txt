# Property tests for items, containers, loot, decay, imbuements, charms, trade,
# houses, depot and combat. Each file is registered with
# target_sources(canary_props PRIVATE <file>).

target_sources(
    canary_props
    PRIVATE container_capacity_properties.cpp
            container_iteration_properties.cpp
            item_attribute_properties.cpp
            item_decay_properties.cpp
            combat_chance_properties.cpp
            imbuement_properties.cpp
)
