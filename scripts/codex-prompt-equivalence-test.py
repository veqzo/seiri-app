import importlib.util
import sys
import unittest
from pathlib import Path

sys.dont_write_bytecode = True

spec = importlib.util.spec_from_file_location('codex_probe', Path(__file__).with_name('codex-prompt-equivalence.py'))
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)


class NormalizeTest(unittest.TestCase):
    def test_removes_only_volatile_fields_without_changing_input(self):
        original = [{'id': 'one', 'content': [{'id': 'visible', 'text': 'synthetic'}],
                     'internal_chat_message_metadata_passthrough': {'create_time': 1, 'other': 2}}]
        normalized = probe.normalize(original)
        self.assertEqual(normalized, [{'content': [{'id': 'visible', 'text': 'synthetic'}],
                                       'internal_chat_message_metadata_passthrough': {'other': 2}}])
        self.assertEqual(original[0]['id'], 'one')
        self.assertNotEqual(normalized, probe.normalize([{'content': [{'id': 'visible', 'text': 'changed'}],
                                                            'internal_chat_message_metadata_passthrough': {'other': 2}}]))

    def test_rejects_invalid_prompt(self):
        for value in ([], {}, [1]):
            with self.assertRaises(ValueError):
                probe.normalize(value)


if __name__ == '__main__':
    unittest.main()
