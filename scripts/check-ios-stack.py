#!/usr/bin/env python3
"""Cheap SwiftUI guard. The Simulator remains the authority on actual stack use."""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
# These stages used to return one nested opaque type all the way up to body.
STAGES = {
    "DataRoot": "rootContent",
    "DataThreadsView": "listContent homeNavigation homeDestinations",
    "DataThreadView": "threadContent threadWithDraft threadWithUpdates threadNavigation threadDestinations composer",
}
TRIVIA = re.compile(r'//[^\n]*|/\*.*?\*/|""".*?"""|"(?:\\.|[^"\\])*"', re.S)
VIEW = re.compile(r'\bstruct\s+(\w+)[^{;]*?:[^{;]*?\bView\b[^{;]*\{')
EXTENSION = re.compile(r'\bextension\s+(\w+)[^{;]*\{')
DIRECTIVE = re.compile(r'^[ \t]*#(?:if|elseif|else|endif)\b[^\n]*', re.M)
MEMBER = re.compile(r'\b(?:var|func)\s+(\w+)\s*(?:\([^{}]*?\)\s*->|:)\s*(some\s+View|AnyView)\s*\{')
# Count consecutive modifiers even when they have multi-line arguments or trailing closures.
CHAIN = re.compile(r'(?:\s*\.\w+\s*@(?:\s*@)?)+')
PAIR = re.compile(r'\([^(){}]*\)|\{[^(){}]*\}')


def scan(source):
    source = TRIVIA.sub(lambda m: ' ' if m[0].startswith('/') else '""', source)
    source = DIRECTIVE.sub('', source)
    ends, stack = {}, []
    for token in re.finditer(r'[{}]', source):
        if token[0] == '{':
            stack.append(token.start())
        elif stack:
            ends[stack.pop()] = token.start()
    for view in (*VIEW.finditer(source), *EXTENSION.finditer(source)):
        name = view[1]
        body = source[view.end():ends.get(view.end()-1, len(source))]
        for stage in STAGES.get(name, '').split() if view.re is VIEW else ():
            if not re.search(r'\bvar\s+' + stage + r'\s*:\s*AnyView\s*\{', body):
                yield f'{name}.{stage} must keep its AnyView boundary'
        for member in MEMBER.finditer(body):
            if member[2] == 'AnyView':
                continue
            start = view.end() + member.end()
            value = source[start:ends.get(start-1, start)]
            # Check each builder closure before collapsing it. Otherwise wrapping
            # a deep chain in a single Group or NavigationStack hides it.
            def longest_chain(text):
                return max((chain[0].count('.') for chain in CHAIN.finditer(text)), default=0)

            longest = 0

            def collapse(pair):
                nonlocal longest
                if pair[0].startswith('{'):
                    longest = max(longest, longest_chain(pair[0]))
                return '@'

            depth = 0
            while True:
                reduced = PAIR.sub(collapse, value)
                if reduced == value:
                    break
                depth += 1
                value = reduced
            if depth > 20:
                yield f'{name}.{member[1]} nests {depth} levels. Extract a child view.'
            count = max(longest, longest_chain(value))
            if count > 16:
                yield f'{name}.{member[1]} has {count} modifiers. Split it into smaller views or AnyView stages.'


def main():
    sources = ROOT / 'mobile/ios/Backplane'
    errors = []
    data_views = (sources / 'DataViews.swift').read_text()
    for name in STAGES:
        if not re.search(r'\bstruct\s+' + name + r'\b', data_views):
            errors.append(f'Missing protected screen {name}. Update its stack policy.')
    for file in sorted(sources.rglob('*.swift')):
        errors.extend(f'{file.name} {error}' for error in scan(file.read_text()))
    if errors:
        sys.exit('\n'.join(errors))
    print('iOS SwiftUI stack policy passed')


if __name__ == '__main__':
    main()
