"""snspost 화면 앱(tkinter). 폴더 고르기 → 사진·글 미리보기 → 확인 창 → 게시.

CLI와 같은 기능(post_folder, x_api, instagram)을 그대로 쓴다.
"""

from __future__ import annotations

import json
import os
import queue
import subprocess
import sys
import threading
import tkinter as tk
from pathlib import Path
from tkinter import filedialog, messagebox, ttk

from . import instagram, instagram_api, x_api
from .post_folder import PostFolder

HOME = Path(os.environ.get("SNSPOST_HOME", Path.home() / ".snspost"))
SETTINGS = HOME / "gui.json"
FONT = ("Malgun Gothic", 10)
FONT_B = ("Malgun Gothic", 10, "bold")
THUMB = 150
NAMES = {"x": "X", "instagram": "인스타"}


def _load_settings() -> dict:
    try:
        return json.loads(SETTINGS.read_text(encoding="utf-8"))
    except Exception:
        return {}


def _save_settings(d: dict) -> None:
    HOME.mkdir(parents=True, exist_ok=True)
    SETTINGS.write_text(json.dumps(d, ensure_ascii=False, indent=2), encoding="utf-8")


def _is_post_folder(p: Path) -> bool:
    try:
        return p.is_dir() and any(f.suffix.lower() in (".jpg", ".jpeg", ".png", ".webp") for f in p.iterdir()) \
            and any(f.suffix.lower() == ".txt" for f in p.iterdir())
    except OSError:
        return False


class App(tk.Tk):
    def __init__(self):
        super().__init__()
        self.title("snspost — SNS 업로드")
        self.geometry("1280x820")
        self.option_add("*Font", FONT)
        self.settings = _load_settings()
        self.queue: queue.Queue = queue.Queue()
        self.busy = False
        self.thumbs: list = []
        self.current: dict[str, PostFolder | None] = {"x": None, "instagram": None}
        self.codes: dict[str, str] = {}

        self._build()
        root = self.settings.get("root")
        if root and Path(root).is_dir():
            self.set_root(Path(root))
        self.after(100, self._drain)

    # ---------------- 화면 구성 ----------------
    def _build(self):
        top = ttk.Frame(self, padding=8)
        top.pack(fill="x")
        ttk.Button(top, text="게시물 폴더들이 있는 곳 고르기", command=self.pick_root).pack(side="left")
        self.root_label = ttk.Label(top, text="(아직 고르지 않음)")
        self.root_label.pack(side="left", padx=8)
        ttk.Button(top, text="인스타 로그인 창", command=self.ig_login).pack(side="right")
        ttk.Button(top, text="X 연결 확인", command=self.x_check).pack(side="right", padx=4)

        body = ttk.PanedWindow(self, orient="horizontal")
        body.pack(fill="both", expand=True, padx=8)

        left = ttk.Frame(body, width=260)
        ttk.Label(left, text="게시물", font=FONT_B).pack(anchor="w")
        self.listbox = tk.Listbox(left, width=34, activestyle="none", exportselection=False)
        self.listbox.pack(fill="both", expand=True)
        self.listbox.bind("<<ListboxSelect>>", lambda e: self.on_select())
        ttk.Button(left, text="새로고침", command=self.refresh_list).pack(fill="x", pady=4)
        body.add(left, weight=1)

        right = ttk.Frame(body)
        body.add(right, weight=4)

        self.tabs = ttk.Notebook(right)
        self.tabs.pack(fill="both", expand=True)
        self.tab_widgets = {}
        for platform in ("x", "instagram"):
            self.tab_widgets[platform] = self._build_tab(platform)

        logf = ttk.Frame(self, padding=(8, 0, 8, 8))
        logf.pack(fill="x")
        ttk.Label(logf, text="진행 기록", font=FONT_B).pack(anchor="w")
        self.log = tk.Text(logf, height=7, state="disabled", bg="#f6f6f6")
        self.log.pack(fill="x")

    def _build_tab(self, platform: str) -> dict:
        f = ttk.Frame(self.tabs, padding=8)
        self.tabs.add(f, text=NAMES[platform])
        w: dict = {}

        canvas = tk.Canvas(f, height=THUMB + 40, highlightthickness=0)
        sb = ttk.Scrollbar(f, orient="horizontal", command=canvas.xview)
        canvas.configure(xscrollcommand=sb.set)
        canvas.pack(fill="x")
        sb.pack(fill="x")
        strip = ttk.Frame(canvas)
        canvas.create_window((0, 0), window=strip, anchor="nw")
        strip.bind("<Configure>", lambda e, c=canvas: c.configure(scrollregion=c.bbox("all")))
        w["strip"] = strip

        mid = ttk.Frame(f)
        mid.pack(fill="both", expand=True, pady=6)
        w["text"] = tk.Text(mid, wrap="word", height=12)
        w["text"].pack(side="left", fill="both", expand=True)
        side = ttk.Frame(mid, padding=(8, 0))
        side.pack(side="left", fill="y")
        w["info"] = ttk.Label(side, text="", justify="left", wraplength=320)
        w["info"].pack(anchor="nw")

        opts = ttk.Frame(side)
        opts.pack(anchor="w", pady=8)
        if platform == "x":
            w["via"] = tk.StringVar(value="api")
            ttk.Label(opts, text="5장 이상일 때 답글 글:").pack(anchor="w")
            w["reply"] = ttk.Entry(opts, width=36)
            w["reply"].pack(anchor="w")
            w["reply"].bind("<KeyRelease>", lambda e: self.render("x"))
        else:
            w["via"] = tk.StringVar(value="browser")
            ttk.Label(opts, text="비율 맞추기:").pack(anchor="w")
            w["fit"] = tk.StringVar(value="pad")
            ttk.Radiobutton(opts, text="흰 여백 붙이기(사진 전체 유지)", variable=w["fit"], value="pad",
                            command=lambda: self.render("instagram")).pack(anchor="w")
            ttk.Radiobutton(opts, text="가운데 자르기", variable=w["fit"], value="crop",
                            command=lambda: self.render("instagram")).pack(anchor="w")
            w["manual"] = tk.BooleanVar(value=True)
            ttk.Checkbutton(opts, text="공유 버튼은 내가 직접 누름", variable=w["manual"]).pack(anchor="w", pady=(6, 0))

        btns = ttk.Frame(side)
        btns.pack(anchor="w", pady=8, fill="x")
        ttk.Button(btns, text="글 파일 열기(메모장)", command=lambda p=platform: self.open_text(p)).pack(fill="x")
        w["post"] = ttk.Button(btns, text=f"{NAMES[platform]}에 올리기…", command=lambda p=platform: self.post(p))
        w["post"].pack(fill="x", pady=(6, 0))
        return w

    # ---------------- 동작 ----------------
    def write(self, msg: str):
        self.queue.put(("log", msg))

    def _drain(self):
        try:
            while True:
                kind, payload = self.queue.get_nowait()
                if kind == "log":
                    self.log.configure(state="normal")
                    self.log.insert("end", str(payload) + "\n")
                    self.log.see("end")
                    self.log.configure(state="disabled")
                elif kind == "done":
                    self.busy = False
                    self.refresh_list(keep=True)
                    title, text, ok = payload
                    (messagebox.showinfo if ok else messagebox.showerror)(title, text)
        except queue.Empty:
            pass
        self.after(100, self._drain)

    def pick_root(self):
        d = filedialog.askdirectory(title="게시물 폴더들이 들어 있는 폴더를 고르세요")
        if d:
            self.set_root(Path(d))

    def set_root(self, root: Path):
        self.root_dir = root
        self.settings["root"] = str(root)
        _save_settings(self.settings)
        self.root_label.configure(text=str(root))
        self.refresh_list()

    def refresh_list(self, keep: bool = False):
        if not getattr(self, "root_dir", None):
            return
        sel = self.listbox.curselection()
        self.folders = [p for p in sorted(self.root_dir.iterdir()) if _is_post_folder(p)]
        if _is_post_folder(self.root_dir):
            self.folders.insert(0, self.root_dir)
        self.listbox.delete(0, "end")
        for p in self.folders:
            marks = []
            for plat in ("x", "instagram"):
                try:
                    if PostFolder(path=p.resolve(), platform=plat).already_posted():
                        marks.append(f"{NAMES[plat]}✓")
                except Exception:
                    pass
            self.listbox.insert("end", f"{p.name}   {' '.join(marks)}")
        if keep and sel:
            self.listbox.selection_set(sel[0])
            self.on_select()

    def on_select(self):
        sel = self.listbox.curselection()
        if not sel:
            return
        folder = self.folders[sel[0]]
        for plat in ("x", "instagram"):
            try:
                self.current[plat] = PostFolder.load(folder, plat)
            except Exception as e:
                self.current[plat] = None
                self.tab_widgets[plat]["info"].configure(text=f"이 게시물엔 {NAMES[plat]} 글이 없습니다.\n{e}")
            self.render(plat)

    def render(self, plat: str):
        from PIL import Image, ImageTk

        w = self.tab_widgets[plat]
        for child in w["strip"].winfo_children():
            child.destroy()
        w["text"].configure(state="normal")
        w["text"].delete("1.0", "end")
        folder = self.current.get(plat)
        if not folder:
            w["text"].configure(state="disabled")
            w["post"].configure(state="disabled")
            return

        problems, notes = [], []
        if plat == "x":
            images = folder.images
            groups = x_api.split_images(images)
            labels = {}
            for gi, g in enumerate(groups):
                for p in g:
                    labels[p] = "본 게시물" if gi == 0 else f"답글 {gi}"
            n = x_api.weighted_length(folder.text)
            notes.append(f"글자 수 {n}/{x_api.MAX_WEIGHT} (한글·일본어 2자)")
            if n > x_api.MAX_WEIGHT:
                problems.append("글이 너무 깁니다")
            if len(groups) > 1:
                notes.append(f"사진 {len(images)}장 → 4장씩, 답글 {len(groups) - 1}개")
                rn = x_api.weighted_length(w["reply"].get())
                if rn > x_api.MAX_WEIGHT:
                    problems.append("답글 글이 너무 깁니다")
            extra = f"reply:{w['reply'].get()}"
        else:
            _, images, prep_notes = instagram_api.prepare_images(folder.images, w["fit"].get(), "white")
            labels = {p: "" for p in images}
            notes.append(prep_notes[0])
            n = len(folder.text)
            notes.append(f"글자 수 {n}/{instagram.MAX_CAPTION}")
            if n > instagram.MAX_CAPTION:
                problems.append("글이 너무 깁니다")
            if len(images) > instagram.MAX_IMAGES:
                problems.append(f"사진은 {instagram.MAX_IMAGES}장까지")
            if folder.text.count("#") > instagram.MAX_HASHTAGS:
                problems.append(f"해시태그는 {instagram.MAX_HASHTAGS}개까지")
            extra = f"browser|{w['fit'].get()}|white"

        self.thumbs = [t for t in self.thumbs if t[0] != plat]
        for i, p in enumerate(images, 1):
            im = Image.open(p)
            im.thumbnail((THUMB, THUMB))
            tkimg = ImageTk.PhotoImage(im)
            self.thumbs.append((plat, tkimg))
            cell = ttk.Frame(w["strip"], padding=4)
            cell.pack(side="left")
            tk.Label(cell, image=tkimg, bg="#ddd").pack()
            ttk.Label(cell, text=f"{i}. {labels.get(p, '')}").pack()

        w["text"].insert("1.0", folder.text)
        w["text"].configure(state="disabled")
        done = folder.already_posted()
        if done:
            notes.append(f"이미 {len(done)}번 올린 게시물입니다")
        self.codes[plat] = folder.confirm_code(extra)
        info = "\n".join(notes + [f"✗ {p}" for p in problems])
        w["info"].configure(text=f"글 파일: {folder.text_source}\n{info}")
        w["post"].configure(state="disabled" if problems or self.busy else "normal")

    def open_text(self, plat: str):
        folder = self.current.get(plat)
        if not folder:
            return
        name = folder.text_source.split(" [")[0]
        path = folder.path / name
        if sys.platform == "win32":
            subprocess.Popen(["notepad.exe", str(path)])
        else:
            subprocess.Popen(["open" if sys.platform == "darwin" else "xdg-open", str(path)])
        self.write(f"메모장에서 고친 뒤 저장하고 '새로고침'을 누르세요: {path}")

    def post(self, plat: str):
        if self.busy:
            return
        folder = self.current.get(plat)
        if not folder:
            return
        w = self.tab_widgets[plat]
        # 화면을 그린 뒤 파일이 바뀌었는지 확인(CLI의 확인 코드와 같은 역할)
        old = self.codes.get(plat)
        self.render(plat)
        if self.codes.get(plat) != old:
            messagebox.showwarning("내용이 바뀜", "미리보기 뒤에 사진이나 글이 바뀌었습니다. 새 미리보기를 확인하고 다시 눌러 주세요.")
            return
        force = False
        if folder.already_posted():
            if not messagebox.askyesno("이미 올린 게시물", "이 게시물은 이미 올린 기록이 있습니다. 그래도 다시 올릴까요?"):
                return
            force = True
        if plat == "x":
            msg = (f"X(@ 연결된 계정)에 지금 올립니다.\n\n폴더: {folder.path.name}\n사진 {len(folder.images)}장"
                   f"{' (답글로 나눔)' if len(folder.images) > 4 else ''}\n비용: 글 1개당 약 $0.015\n\n올릴까요?")
        else:
            manual = w["manual"].get()
            msg = (f"인스타에 {'공유 직전까지 채웁니다(공유는 직접 누름)' if manual else '지금 올립니다'}.\n\n"
                   f"폴더: {folder.path.name}\n사진 {len(folder.images)}장\n\n진행할까요?")
        if not messagebox.askyesno("게시 확인", msg):
            return
        self.busy = True
        w["post"].configure(state="disabled")
        threading.Thread(target=self._run_post, args=(plat, folder, force), daemon=True).start()

    def _run_post(self, plat: str, folder: PostFolder, force: bool):
        w = self.tab_widgets[plat]
        try:
            if plat == "x":
                ids: list[str] = []
                try:
                    x_api.post_thread(folder.images, folder.text, w["reply"].get(), log=self.write, ids=ids)
                finally:
                    if ids:
                        folder.add_record({"via": "api", "ids": ids, "url": f"https://x.com/i/status/{ids[0]}",
                                           "complete": len(ids) == len(x_api.split_images(folder.images))})
                self.queue.put(("done", ("완료", f"X에 올렸습니다.\nhttps://x.com/i/status/{ids[0]}", True)))
            else:
                _, prepared, _ = instagram_api.prepare_images(folder.images, w["fit"].get(), "white")
                manual = w["manual"].get()
                result = instagram.post(prepared, folder.text, share=not manual, log=self.write)
                if result.get("shared"):
                    folder.add_record({"via": "browser", "screenshot": result["screenshot"]})
                    self.queue.put(("done", ("완료", "인스타에 공유했습니다.", True)))
                else:
                    self.queue.put(("done", ("끝", "공유 직전 화면을 닫았습니다. 직접 공유하셨다면 '이미 올림' 기록은 남지 않습니다.", True)))
        except Exception as e:
            self.write(f"오류: {e}")
            self.queue.put(("done", ("오류", str(e), False)))

    def x_check(self):
        def run():
            try:
                me = x_api.whoami()
                self.write(f"X 연결됨: @{me.get('username')}")
            except Exception as e:
                self.write(f"X 연결 안 됨: {e}  (PowerShell에서 snspost x login)")
        threading.Thread(target=run, daemon=True).start()

    def ig_login(self):
        if self.busy:
            return
        self.busy = True

        def run():
            try:
                ok = instagram.login(log=self.write)
                self.queue.put(("done", ("인스타 로그인", "로그인되어 있습니다." if ok else "로그인을 확인하지 못했습니다.", ok)))
            except Exception as e:
                self.queue.put(("done", ("오류", str(e), False)))
        threading.Thread(target=run, daemon=True).start()


def main() -> None:
    App().mainloop()


if __name__ == "__main__":
    main()
