# Seeds for gpui-mouse-nav.py (run inside gpui-f-rows.py before the hub starts): the theme, and a message in each thread so a picture says which is open.
seed.append({'$': 'SettingSet', 'key': 'ui.theme', 'value': os.environ.get('NAV_THEME', 'dark'), 'at': now + 6})
for i in (1, 2, 3):
    seed.append({'$': 'MessagePosted', 'thread': 't%d' % i, 'msg': 'm%d' % i, 'role': 'user', 'text': 'This is thread number %d, with a long line of text so the pictures differ: https://example.com/thread/%d' % (i, i), 'at': now + 7})
