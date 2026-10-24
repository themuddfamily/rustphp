Feature: Calculator
  In order to count
  As a user
  I need to add numbers

  Scenario: Adding two numbers
    Given I have the number 2
    When I add 3
    Then the result should be 5

  Scenario: A wrong expectation
    Given I have the number 2
    When I add 2
    Then the result should be 5

  Scenario: Undefined step
    Given I have the number 1
    When I multiply by 3

  Scenario Outline: Many sums
    Given I have the number <a>
    When I add <b>
    Then the result should be <sum>

    Examples:
      | a | b | sum |
      | 1 | 1 | 2   |
      | 2 | 2 | 5   |
