#!/usr/bin/env python3
"""ui/*.slint 의 @tr 문구로 translations/en/.../unim-keymap-studio.po 를 만든다.

영어 문구는 locales/ko.yml·en.yml 에서 같은 한국어 값을 찾아 가져온다. Slint 는 @tr 의 문맥을
감싼 컴포넌트 이름으로 잡으므로 msgctxt 에 그 이름을 쓴다. 실행 위치: unim-keymap-studio/.
"""
import re,sys,glob
def load(p):
    d={}
    for line in open(p,encoding='utf-8'):
        m=re.match(r'^([a-z0-9_]+):\s*(.*)$',line.rstrip('\n'))
        if not m: continue
        v=m.group(2).strip()
        if len(v)>=2 and v[0]==v[-1] and v[0] in '"\'': v=v[1:-1]
        d[m.group(1)]=v
    return d
ko=load('locales/ko.yml'); en=load('locales/en.yml')
rev={}
for k,v in ko.items():
    if k in en: rev.setdefault(v,en[k])
manual=dict(l.split('\t') for l in open(sys.argv[1],encoding='utf-8').read().splitlines() if '\t' in l) if len(sys.argv)>1 else {}
strs=[]
for f in sorted(glob.glob('ui/*.slint')):
    comp=''
    for line in open(f,encoding='utf-8'):
        m=re.match(r'^(?:export\s+)?(?:component|global)\s+([A-Za-z0-9_-]+)',line)
        if m: comp=m.group(1)
        for m in re.finditer(r'@tr\("((?:[^"\\]|\\.)*)"(?:\s*=>\s*"((?:[^"\\]|\\.)*)")?\)',line):
            key=(comp,m.group(1)) if m.group(2) is None else (m.group(1),m.group(2))
            if key not in strs: strs.append(key)
out=['msgid ""','msgstr ""','"Project-Id-Version: unim-keymap-studio\\n"','"POT-Creation-Date: 2026-12-15 00:00+0900\\n"','"PO-Revision-Date: 2026-12-15 00:00+0900\\n"','"Last-Translator: UNIM\\n"','"Language-Team: English\\n"','"Language: en\\n"','"MIME-Version: 1.0\\n"','"Content-Type: text/plain; charset=UTF-8\\n"','"Content-Transfer-Encoding: 8bit\\n"','"Plural-Forms: nplurals=2; plural=(n != 1);\\n"','']
miss=[]
esc=lambda x:x.replace('\\','\\\\').replace('"','\\"')
for ctx,s in strs:
    e={('tab','자판'):'Keymap',('badge','활성'):'active',('badge','비활성'):'inactive',
       ('StudioWindow','활성'):'Active',('StudioWindow','접기'):'Collapse',('StudioWindow','펼치기'):'Expand',
       ('StudioWindow','파일 선택 창이 열려 있습니다. 그 창에서 고르거나 닫으면 계속합니다.'):
           'A file chooser is open. Pick a file there or close it to continue.'}.get((ctx,s)) or manual.get(s) or rev.get(s)
    if e is None: miss.append(s); continue
    out+= [f'msgctxt "{ctx}"', f'msgid "{s}"', f'msgstr "{esc(e)}"','']
open('translations/en/LC_MESSAGES/unim-keymap-studio.po','w',encoding='utf-8').write('\n'.join(out))
print(len(strs),'strings; missing:'); print('\n'.join(miss))
