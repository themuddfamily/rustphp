Feature: Calculator
  In order to add numbers
  As a user
  I need a calculator

  Scenario: Adding two numbers
    Given I have a calculator
    When I add 2 and 3
    Then the result should be 5

  Scenario: A wrong sum
    Given I have a calculator
    When I add 2 and 2
    Then the result should be 5

  Scenario: An undefined step
    Given I have a calculator
    And I press the magic button

  Scenario Outline: Many sums
    Given I have a calculator
    When I add <a> and <b>
    Then the result should be <sum>

    Examples:
      | a | b | sum |
      | 1 | 1 | 2   |
      | 2 | 2 | 5   |
      | 3 | 3 | 6   |
