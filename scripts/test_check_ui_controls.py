#!/usr/bin/env python3
"""Unit tests for `scripts/check_ui_controls.py`."""

import pathlib
import sys
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))

import check_ui_controls as cuc  # noqa: E402


def bad(src):
    return [line for line, _ in cuc.scan(src)[0]]


class Controls(unittest.TestCase):
    def test_a_native_control_needs_an_id(self):
        for tag in sorted(cuc.NATIVE):
            self.assertEqual(bad(f'<{tag} class="x">'), [1], tag)
            self.assertEqual(bad(f'<{tag} data-control="x">'), [], tag)

    def test_the_id_may_follow_a_handler_with_comparisons(self):
        src = """view! {
            <button
                on:click=move |_| { if a > b { x(">"); } }
                data-control="late"
            >
        }"""
        self.assertEqual(bad(src), [])
        self.assertEqual(bad(src.replace('data-control="late"', "")), [2])

    def test_the_next_elements_id_does_not_count(self):
        self.assertEqual(bad('<button class="x"><i data-control="y"></i>'), [1])

    def test_an_element_that_handles_a_press_is_a_control(self):
        self.assertEqual(bad('<div class="row" on:click=f>'), [1])
        self.assertEqual(bad('<div class="row" on:touchstart=f data-control=control>'), [1])
        self.assertEqual(
            bad('<div on:touchstart=f data-control=control data-gesture="hold">'), []
        )
        self.assertEqual(bad('<div class="row">'), [])

    def test_a_gesture_is_one_the_page_knows(self):
        for value, want in (("hold", []), ("hodl", [1]), ("", [1])):
            self.assertEqual(
                bad(f'<div data-control="x" data-gesture="{value}">'), want, value
            )

    def test_overlays_are_no_controls(self):
        self.assertEqual(bad('<div class="eq-overlay" on:click=close>'), [])
        src = 'class=move || if v { "modal-overlay visible" } else { "modal-overlay" }'
        self.assertEqual(bad(f"<div {src} on:click=close>"), [])

    def test_comments_and_strings_are_no_views(self):
        self.assertEqual(bad('// <button>\n/// `<input type="range">`\n'), [])
        self.assertEqual(bad('let s = "<button>";'), [])

    def test_a_view_after_the_tests_or_a_quote_character_is_read(self):
        self.assertEqual(bad("#[cfg(test)]\nmod tests {}\n<button>"), [3])
        self.assertEqual(bad("let q = '\"';\n<button>"), [2])

    def test_a_dialogs_prop_names_its_two_buttons(self):
        src = '<ConfirmDialog\n visible=v\n control="x" />'
        self.assertEqual(cuc.scan(src), ([], {"x-confirm", "x-cancel"}))

    def test_ids_are_collected_and_checked(self):
        src = '<button data-control="a-1"><Fader control="level" />'
        self.assertEqual(cuc.scan(src), ([], {"a-1", "level"}))
        self.assertEqual(bad('<button data-control="Not Good">'), [1])
        self.assertEqual(bad('<Fader control="no_underscore" />'), [1])


if __name__ == "__main__":
    unittest.main()
