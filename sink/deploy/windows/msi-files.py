"""The MSI's files from the installer's stage: one component a file, under INSTALLDIR,
the extension's folders as directories (sink/deploy/windows/build.sh → quasar-sink.wxs).
Stable ids and GUIDs from the file's path: an update replaces the same components. Per
user (%LOCALAPPDATA%): each component's key — a value under HKCU, and every folder made
here is removed on uninstall."""
import hashlib, os, sys, uuid
from xml.sax.saxutils import quoteattr

stage = sys.argv[1]
NS = uuid.UUID("6b1d6b0e-4f3a-4c55-9d2e-7a51c0de5e11")
skip = {"quasar-sink.ico", "files.wxs"}  # the icon is in the main file (shortcut, Add/Remove)
ids, refs, out = set(), [], []


def ident(prefix, rel):
    i = prefix + hashlib.sha1(rel.encode()).hexdigest()[:16]
    assert i not in ids
    ids.add(i)
    return i


def walk(rel, depth):
    pad = "  " * depth
    here = os.path.join(stage, rel)
    for name in sorted(os.listdir(here)):
        r = os.path.join(rel, name) if rel else name
        p = os.path.join(stage, r)
        if os.path.isdir(p):
            d = ident("d", r)
            out.append(f"{pad}<Directory Id={quoteattr(d)} Name={quoteattr(name)}>")
            c = ident("c", r + "/")
            refs.append(c)
            out.append(f"{pad}  <Component Id={quoteattr(c)} Guid={quoteattr(str(uuid.uuid5(NS, r + '/')).upper())}>")
            out.append(f"{pad}    <RemoveFolder Id={quoteattr(ident('r', r))} On=\"uninstall\"/>")
            out.append(f"{pad}    <RegistryValue Root=\"HKCU\" Key=\"Software\\quasar-sink\\files\" Name={quoteattr(r + '/')} Type=\"integer\" Value=\"1\" KeyPath=\"yes\"/>")
            out.append(f"{pad}  </Component>")
            walk(r, depth + 1)
            out.append(f"{pad}</Directory>")
        elif not rel and name in skip:
            continue
        else:
            c = ident("c", r)
            refs.append(c)
            out.append(f"{pad}<Component Id={quoteattr(c)} Guid={quoteattr(str(uuid.uuid5(NS, r)).upper())}>")
            fid = "TrayExe" if r == "quasar-sink-tray.exe" else ident("f", r)
            out.append(f"{pad}  <File Id={quoteattr(fid)} Name={quoteattr(name)} Source={quoteattr(p)}/>")
            out.append(f"{pad}  <RegistryValue Root=\"HKCU\" Key=\"Software\\quasar-sink\\files\" Name={quoteattr(r)} Type=\"integer\" Value=\"1\" KeyPath=\"yes\"/>")
            out.append(f"{pad}</Component>")


walk("", 3)
print('<?xml version="1.0" encoding="utf-8"?>')
print('<Wix xmlns="http://schemas.microsoft.com/wix/2006/wi">')
print("  <Fragment>")
print('    <DirectoryRef Id="INSTALLDIR">')
print("\n".join(out))
print("    </DirectoryRef>")
print('    <ComponentGroup Id="Files">')
for c in refs:
    print(f'      <ComponentRef Id="{c}"/>')
print("    </ComponentGroup>")
print("  </Fragment>")
print("</Wix>")
