# Seed for the desktop web editor and clipboard screenshot test.
import subprocess
# Missing saved editor exercises the visible failure path without starting a GUI.
prefs = os.path.join(os.path.dirname(HOME), ".config", "backplane-gpui")
os.makedirs(prefs, exist_ok=True)
with open(os.path.join(prefs, "local-settings.json"), "w") as f:
    json.dump({"editor": "missing-editor"}, f)
project = P("Capture")
os.makedirs(os.path.join(project, "src"))
def git(*args):
    subprocess.run(["git", *args], cwd=project, check=True)
git("init", "-q")
file = os.path.join(project, "src", "capture.rs")
with open(file, "w") as f:
    f.write("fn capture() {\n    let gain = 1;\n}\n")
with open(os.path.join(project, "src", "ADC µs #2 (gain).rs"), "w") as extra:
    extra.write("// Scope calibration\n")
git("add", ".")
tree = subprocess.check_output(["git", "write-tree"], cwd=project).decode().strip()
author = "Test <person@example.com> 1700000000 +0000"
body = f"tree {tree}\nauthor {author}\ncommitter {author}\n\nfixture\n"
commit = subprocess.check_output(["git","hash-object","-w","-t","commit","--stdin"],cwd=project,input=body.encode()).decode().strip()
git("update-ref", "HEAD", commit)
git("update-ref", "refs/backplane/checkpoints/dDE/turn/0", "HEAD")
with open(file, "w") as f:
    f.write("fn capture() {\n    let gain = 2;\n}\n")
seed.append({"$":"ProjectCreated","id":"p1","title":"Capture","root":project,"at":now})
for tid,title in [("t1","ADC input noise"),("t2","Clock tree")]:
    seed.append({"$":"ThreadCreated","id":tid,"project":"p1","title":title,"env":"local","branch":"","worktree":"","provider":"claude","model":"opus","at":now})
seed.extend([
    {"$":"MessagePosted", "thread":"t2", "msg":"m0", "role":"user", "text":"Check the reference clock.", "at":now},
    {"$":"MessagePosted", "thread":"t1", "msg":"m1", "role":"user", "text":"Where is the channel gain set?", "at":now+1},
    {"$":"ActivityLogged", "thread":"t1", "act":"a1", "tone":"tool", "kind":"Read", "summary":"src/capture.rs:2:9", "at":now+2},
    {"$":"MessagePosted", "thread":"t1", "msg":"m2", "role":"assistant", "text":f"The gain is set in [capture.rs:2](file://{file}:2:9).", "at":now+3},
])
with open(P("dense.json"),"w") as f:
    json.dump({},f)
