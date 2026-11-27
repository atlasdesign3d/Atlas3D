package com.atlasdesign3d.atlas3d;

import android.app.Activity;
import android.app.Fragment;
import android.content.ClipData;
import android.content.ContentResolver;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;

/**
 * Tiny bridge to the system file picker (Storage Access Framework).
 * NativeActivity cannot receive onActivityResult, so a headless Fragment
 * does. The Rust side loads this class from an embedded dex and polls
 * `<root>/saf/last.txt` for the outcome.
 */
public final class AtlasBridge {
    private static final int REQ = 7201;
    private static final long MAX_BYTES = 512L * 1024 * 1024;

    private AtlasBridge() {}

    /** Opens the system "open document" picker; copies the picks into destDir. */
    public static void pick(final Activity activity, final boolean multiple, final String[] mimes, final String destDir, final String status) {
        activity.runOnUiThread(new Runnable() {
            public void run() {
                try {
                    Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
                    intent.addCategory(Intent.CATEGORY_OPENABLE);
                    intent.setType("*/*");
                    if (mimes != null && mimes.length > 0) intent.putExtra(Intent.EXTRA_MIME_TYPES, mimes);
                    intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, multiple);
                    host(activity, new Op(intent, false, destDir, null, status));
                } catch (Throwable t) {
                    write(status, "pick:err:" + t);
                }
            }
        });
    }

    /** Opens the system "create document" picker and copies srcPath into it. */
    public static void save(final Activity activity, final String name, final String mime, final String srcPath, final String status) {
        activity.runOnUiThread(new Runnable() {
            public void run() {
                try {
                    Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT);
                    intent.addCategory(Intent.CATEGORY_OPENABLE);
                    intent.setType(mime);
                    intent.putExtra(Intent.EXTRA_TITLE, name);
                    host(activity, new Op(intent, true, null, srcPath, status));
                } catch (Throwable t) {
                    write(status, "save:err:" + t);
                }
            }
        });
    }

    private static void host(Activity activity, Op op) {
        Host fragment = new Host();
        fragment.op = op;
        activity.getFragmentManager().beginTransaction().add(fragment, "atlas-saf").commit();
    }

    private static final class Op {
        final Intent intent; final boolean save; final String dest; final String src; final String status;
        Op(Intent i, boolean s, String d, String src, String st) { intent = i; save = s; dest = d; this.src = src; status = st; }
    }

    public static final class Host extends Fragment {
        Op op;
        @Override public void onCreate(android.os.Bundle b) {
            super.onCreate(b);
            setRetainInstance(true);
            if (op == null) { detach(); return; }
            try { startActivityForResult(op.intent, REQ); }
            catch (Throwable t) { write(op.status, (op.save ? "save" : "pick") + ":err:" + t); detach(); }
        }
        private void detach() {
            try { getFragmentManager().beginTransaction().remove(this).commitAllowingStateLoss(); } catch (Throwable ignored) {}
        }
        @Override public void onActivityResult(int req, int result, final Intent data) {
            final Op o = op;
            final ContentResolver cr = getActivity().getContentResolver();
            detach();
            if (req != REQ || o == null) return;
            if (result != Activity.RESULT_OK || data == null) { write(o.status, (o.save ? "save" : "pick") + ":cancel"); return; }
            new Thread(new Runnable() {
                public void run() {
                    try {
                        if (o.save) {
                            Uri uri = data.getData();
                            if (uri == null) { write(o.status, "save:cancel"); return; }
                            copyOut(cr, uri, o.src);
                            write(o.status, "save:ok:" + displayName(cr, uri, "file"));
                        } else {
                            File dir = new File(o.dest + ".part");
                            dir.mkdirs();
                            int n = 0;
                            ClipData clip = data.getClipData();
                            if (clip != null) {
                                for (int i = 0; i < clip.getItemCount() && i < 64; i++) n += copyIn(cr, clip.getItemAt(i).getUri(), dir) ? 1 : 0;
                            } else if (data.getData() != null) {
                                n += copyIn(cr, data.getData(), dir) ? 1 : 0;
                            }
                            if (n == 0) { dir.delete(); write(o.status, "pick:cancel"); return; }
                            if (!dir.renameTo(new File(o.dest))) throw new java.io.IOException("rename failed");
                            write(o.status, "pick:ok:" + o.dest);
                        }
                    } catch (Throwable t) {
                        write(o.status, (o.save ? "save" : "pick") + ":err:" + t);
                    }
                }
            }, "atlas-saf").start();
        }
    }

    private static String displayName(ContentResolver cr, Uri uri, String fallback) {
        Cursor c = null;
        try {
            c = cr.query(uri, null, null, null, null);
            if (c != null && c.moveToFirst()) {
                int i = c.getColumnIndex("_display_name");
                if (i >= 0 && c.getString(i) != null) return new File(c.getString(i)).getName();
            }
        } catch (Throwable ignored) {
        } finally { if (c != null) c.close(); }
        return fallback;
    }

    private static boolean copyIn(ContentResolver cr, Uri uri, File dir) throws java.io.IOException {
        if (uri == null) return false;
        String name = displayName(cr, uri, "received.bin");
        if (name.equals(".") || name.equals("..") || name.isEmpty()) name = "received.bin";
        File tmp = new File(dir, name + ".part");
        InputStream in = cr.openInputStream(uri);
        if (in == null) return false;
        try (InputStream is = in; OutputStream os = new FileOutputStream(tmp)) {
            byte[] buf = new byte[64 * 1024];
            long total = 0; int n;
            while ((n = is.read(buf)) >= 0) {
                total += n;
                if (total > MAX_BYTES) { tmp.delete(); throw new java.io.IOException("file too large"); }
                os.write(buf, 0, n);
            }
        }
        return tmp.renameTo(new File(dir, name));
    }

    private static void copyOut(ContentResolver cr, Uri uri, String src) throws java.io.IOException {
        OutputStream out = cr.openOutputStream(uri, "wt");
        if (out == null) throw new java.io.IOException("cannot open destination");
        try (InputStream is = new FileInputStream(src); OutputStream os = out) {
            byte[] buf = new byte[64 * 1024]; int n;
            while ((n = is.read(buf)) >= 0) os.write(buf, 0, n);
        }
    }

    private static void write(String path, String text) {
        try (OutputStream os = new FileOutputStream(path)) { os.write(text.getBytes("UTF-8")); } catch (Throwable ignored) {}
    }
}
