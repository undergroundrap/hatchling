"""What pytest loads from a project of its own accord."""

import pytest


@pytest.fixture
def given():
    return "given by the project"
