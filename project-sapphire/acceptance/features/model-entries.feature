@settings-models
Feature: The models the config describes, in the Settings Hub
  The Models card lists the models a scope's config describes (`claude.models`) and edits them in a sheet.
  The core checks each entry as it's typed, so the card can't save one the config's read would refuse.

  Background:
    Given a profile "Work" with 1 active workspaces
    And Claude Code also offers the models "example.zeta-2[1m]" and "example.eta-1"
    And the Workspace Hub is open
    When the user opens Settings from the Workspace Hub menu
    Then the Settings Hub should be visible

  Scenario: A described model is added, goes by its name in the model lists, is edited, replaced for a profile, and removed
    When the user opens the "User Defaults" settings detail
    Then the Models card should list no models
    When the user adds the model "example.zeta-2[1m]" named "Zeta 2", of the family "zeta" version "2.0", answering as "zeta-2-serving-v1"
    Then the Models card should list:
      | name   | id                 | family | version | answers as        | from          |
      | Zeta 2 | example.zeta-2[1m] | zeta   | 2.0     | zeta-2-serving-v1 | User Defaults |
    When the user switches Claude "opus-model" to "Custom"
    Then Claude "opus-model" should suggest the model "example.zeta-2[1m]" as "Zeta 2"
    When the user edits the model "example.zeta-2[1m]", naming it "Zeta Two"
    Then Claude "opus-model" should suggest the model "example.zeta-2[1m]" as "Zeta Two"
    When the user opens the "Work" settings detail
    Then the Models card should list:
      | name     | id                 | family | version | answers as        | from          |
      | Zeta Two | example.zeta-2[1m] | zeta   | 2.0     | zeta-2-serving-v1 | User Defaults |
    And the Models card should not offer to remove the model "example.zeta-2[1m]"
    When the user edits the model "example.zeta-2[1m]", naming it "Zeta (work)"
    Then the Models card should list:
      | name        | id                 | family | version | answers as        | from                                  |
      | Zeta (work) | example.zeta-2[1m] | zeta   | 2.0     | zeta-2-serving-v1 | This profile, replacing User Defaults |
    When the user removes the model "example.zeta-2[1m]"
    Then the Models card should list:
      | name     | id                 | family | version | answers as        | from          |
      | Zeta Two | example.zeta-2[1m] | zeta   | 2.0     | zeta-2-serving-v1 | User Defaults |
    And the profile "Work" config should not have "claude.models"
    When the user opens the "User Defaults" settings detail
    And the user removes the model "example.zeta-2[1m]"
    Then the Models card should list no models
    And the global config should not have "claude.models"

  Scenario: A model the config couldn't be read with can't be saved, and its field says why
    When the user opens the "User Defaults" settings detail
    And the user adds the model "example.zeta-2[1m]" named "Zeta 2", of the family "zeta" version "2", answering as "zeta-2-serving-v1"
    And the user starts adding a model
    Then the model's sheet should not offer Save
    And the model's Model ID field should suggest only "example.eta-1"
    When the user types "example.zeta-2[1m]" as the model's "id"
    Then the model's "id" field should say "Another model here already has this ID"
    When the user types "example.eta-1" as the model's "id"
    And the user types "Eta 1" as the model's "name"
    And the user types "eta" as the model's "family"
    And the user types "one" as the model's "version"
    Then the model's "version" field should say "“one” isn't a version such as 2 or 2.1"
    And the model's sheet should not offer Save
    When the user types "1" as the model's "version"
    Then the model's sheet should offer Save
    When the user cancels the model's sheet
    Then the Models card should list:
      | name   | id                 | family | version | answers as        | from          |
      | Zeta 2 | example.zeta-2[1m] | zeta   | 2       | zeta-2-serving-v1 | User Defaults |
