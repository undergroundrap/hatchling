"""Tests as an agent's project has them, for the image's pytest."""

import os

import pytest


def test_the_projects_own_fixture(given):
    assert given == "given by the project"


def test_a_folder_of_its_own(tmp_path, monkeypatch, capsys):
    monkeypatch.chdir(tmp_path)
    (tmp_path / "a.txt").write_text("a")
    print(os.listdir("."))
    assert capsys.readouterr().out == "['a.txt']\n"


@pytest.mark.parametrize("one", [1, 2])
def test_each(one):
    with pytest.raises(ZeroDivisionError):
        one / 0


@pytest.mark.skipif("BREAK" not in os.environ, reason="fails when it's asked to")
def test_that_fails():
    assert [1, 2] == [1, 3]
