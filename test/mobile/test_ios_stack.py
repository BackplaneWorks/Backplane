"""SwiftUI policy and negative controls, run before any Simulator boots."""
from pathlib import Path
import runpy
import unittest

policy = runpy.run_path(str(Path(__file__).resolve().parents[2] / "scripts/check-ios-stack.py"))


class StackPolicy(unittest.TestCase):
    def test_app(self):
        policy["main"]()

    def test_chain(self):
        source = "struct InboxScreen: View { var body: some View { Text(title) %s } }"
        modifiers = ".padding(4).overlay { Text(title) }\n" * 10
        self.assertTrue(list(policy["scan"](source % modifiers)))
        self.assertFalse(list(policy["scan"](source % ("/*" + modifiers + "*/"))))
        self.assertFalse(list(policy["scan"](source.replace("some View", "AnyView") % modifiers)))

    def test_chain_inside_navigation(self):
        screen = "struct Inbox: View { var body: some View { NavigationStack { Text(title)%s } } }"
        self.assertFalse(list(policy["scan"](screen % (".padding()" * 16))))
        self.assertTrue(list(policy["scan"](screen % (".padding()" * 17))))

    def test_conditional_chain_in_extension(self):
        modifiers = ".padding()\n" * 10
        for header in ["struct InboxScreen: View", "extension DataThreadView"]:
            source = header + " { var body: some View { Text(title)\n" + modifiers + "#if DEBUG\n" + modifiers + "#endif\n} }"
            self.assertTrue(list(policy["scan"](source)))

    def test_nested_containers(self):
        source = "struct Inbox: View { var body: some View { " + "VStack { " * 24 + "Text(title)" + " }" * 26
        self.assertTrue(list(policy["scan"](source)))

    def test_lost_boundary(self):
        errors = list(policy["scan"]("struct DataThreadView: View { var threadContent: some View { Text(title) } }"))
        self.assertIn("DataThreadView.threadContent must keep its AnyView boundary", errors)


if __name__ == "__main__":
    unittest.main()
