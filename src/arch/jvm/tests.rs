//! Tests for reading Java and Kotlin, with small projects of a few files.

use super::*;

fn edges(files: &[(&str, &str)]) -> Vec<String> {
    uses(&files.iter().copied().collect())
        .into_iter()
        .map(|(a, b)| format!("{a} > {b}"))
        .collect()
}

fn signatures(text: &str, kotlin: bool) -> Vec<String> {
    let defs = definitions(text, kotlin);
    for d in &defs {
        // What the offsets say, the text has.
        assert!(text[d.start..].starts_with(&d.text), "{}", d.signature);
        assert!(
            text[d.name_at..]
                .trim_start_matches('`')
                .starts_with(&d.name)
                || text[d.name_at..].starts_with("constructor"),
            "{}",
            d.signature
        );
    }
    defs.into_iter().map(|d| d.signature).collect()
}

#[test]
fn blanks_strings_but_not_the_code_in_them() {
    let blanked = |code: &str, kotlin: bool| {
        let s = strip::strip(code, kotlin);
        assert_eq!(s.code.len(), code.len(), "{code}");
        assert_eq!(s.shown.len(), code.len(), "{code}");
        assert_eq!(s.code.lines().count(), code.lines().count(), "{code}");
        s.code.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    assert_eq!(
        blanked(r#"a("x ${b["y"]} $c é") + d"#, true),
        "a(( b[( )] c )) + d"
    );
    assert_eq!(
        blanked("\"\"\"say \"hi\" { $a\n\"\"\"\" b", true),
        "( a ) b"
    );
    assert_eq!(blanked("$$\"\"\"$no $$yes $${b}\"\"\"", true), "( yes b )");
    assert_eq!(blanked("/* a /* b */ c */ d // e", true), "d");
    assert_eq!(blanked("/* a /* b */ c // d", false), "c");
    assert_eq!(
        blanked(r#"'"' a '\'' b "\"" c"#, false),
        "( ) a ( ) b ( ) c"
    );
    assert_eq!(
        blanked("\"${a}\" \"\"\"\n\\\"\"\" b\"\"\" c", false),
        "( ) ( ) c"
    );
    assert_eq!(
        blanked("fun `it's \"a\" // b`() {}", true),
        "fun _it_s__a_____b_() {}"
    );
    assert_eq!(blanked("\"open {\nb", true), "b");
}

#[test]
fn follows_kotlin_imports() {
    assert_eq!(
        edges(&[
            (
                "app/Main.kt",
                "package app\n\
                 import data.Store.Entry\n\
                 import data.open as openStore\n\
                 import data.Mail as Letter\n\
                 import data.`object`.Odd\n\
                 import other.Label\n\
                 import java.util.*\n\
                 fun main() { openStore(); Label() }\n",
            ),
            ("app/Label.kt", "package app\nclass Label\n"),
            ("data/Mail.kt", "package data\nclass Mail\n"),
            ("data/Odd.kt", "package data.`object`\nobject Odd\n"),
            ("data/Open.kt", "package data\nfun open() {}\n"),
            (
                "data/Store.kt",
                "package data\nclass Store { class Entry }\n"
            ),
        ]),
        [
            "app/Main.kt > data/Mail.kt",
            "app/Main.kt > data/Odd.kt",
            "app/Main.kt > data/Open.kt",
            "app/Main.kt > data/Store.kt",
        ]
    );
}

#[test]
fn follows_names_that_need_no_import() {
    assert_eq!(
        edges(&[
            (
                "a/Screen.kt",
                r#"package a
import b.*
// Unused
/** [Unused] */
class Screen<Generic>(val model: Model) {
    enum class Tab { Home, Search }
    private class Hidden
    val first = Tab.Home
    fun draw(format: String, block: (Hidden) -> Unit) {
        println("Unused ${label("x")} $format")
        model.rows.forEach { total -> println(total) }
        val price = model.price()
        call(limit = 3)
        c.deep.Full.make()
    }
}
"#,
            ),
            ("a/Model.kt", "package a\nclass Model { val rows = 1 }\n"),
            ("a/Label.kt", "package a\nfun label(s: String) = s\n"),
            ("a/Price.kt", "package a\nfun Model.price() = 1\n"),
            ("a/Unused.kt", "package a\nclass Unused\n"),
            (
                "a/Home.kt",
                "package a\nclass Home\nclass Generic\nclass Hidden\n"
            ),
            (
                "a/Limit.kt",
                "package a\nval limit = 1\nval format = 2\nval total = 3\n"
            ),
            ("a/Rows.kt", "package a\nval Screen.rows get() = 2\n"),
            (
                "a/Secret.kt",
                "package a\nprivate fun call(limit: Int) {}\n"
            ),
            ("b/Tab.kt", "package b\nclass Tab\nclass Model\n"),
            ("b/Call.kt", "package b\nfun call(limit: Int) {}\n"),
            (
                "c/deep/Full.kt",
                "package c.deep\nobject Full { fun make() {} }\n"
            ),
        ]),
        [
            "a/Price.kt > a/Model.kt",
            "a/Rows.kt > a/Screen.kt",
            "a/Screen.kt > a/Label.kt",
            "a/Screen.kt > a/Model.kt",
            "a/Screen.kt > a/Price.kt",
            "a/Screen.kt > b/Call.kt",
            "a/Screen.kt > c/deep/Full.kt",
        ]
    );
}

#[test]
fn follows_java() {
    assert_eq!(
        edges(&[
            (
                "a/Main.java",
                r#"package a;
import static b.Tools.trim;
import b.Mail;
import closed.*;
import c.*;
@Marker(Kind = "Unused")
public class Main<Row> extends Base implements Runnable {
    private final Row row; // Unused
    private int point;
    enum State { Idle }
    <T extends Shape> T run(@Nullable Order order) throws Failure {
        String s = """
            Unused \""" Unused
            """;
        point.go();
        if (order instanceof Pair(var a, Shape b)) {}
        idle(State.Idle);
        return new d.Deep.Inner().make(Store::open);
    }
}
"#,
            ),
            ("a/Base.java", "package a;\nclass Base { class Item {} }\n"),
            (
                "a/Failure.java",
                "package a;\nclass Failure extends Exception {}\n"
            ),
            (
                "a/Idle.java",
                "package a;\nclass Idle {}\nclass Row {}\nclass point {}\n"
            ),
            (
                "a/Marker.java",
                "package a;\n@interface Marker { String Kind() default \"\"; }\n"
            ),
            ("a/Order.java", "package a;\nrecord Order(int id) {}\n"),
            (
                "a/Shape.java",
                "package a;\nsealed interface Shape permits Square {}\n"
            ),
            (
                "a/Square.java",
                "package a;\nfinal class Square implements Shape {}\n"
            ),
            ("a/Unused.java", "package a;\nclass Unused {}\n"),
            ("b/Mail.java", "package b;\npublic class Mail {}\n"),
            (
                "b/Tools.java",
                "package b;\npublic class Tools { public static void trim() {} }\n"
            ),
            // Not public, so not what `Store` is elsewhere.
            ("closed/Store.java", "package closed;\nclass Store {}\n"),
            (
                "c/Pair.java",
                "package c;\npublic record Pair(int a, int b) {}\n"
            ),
            ("c/Store.java", "package c;\npublic class Store {}\n"),
            ("c/Order.java", "package c;\npublic class Order {}\n"),
            (
                "d/Deep.java",
                "package d;\npublic class Deep { public static class Inner {} }\n"
            ),
        ]),
        [
            "a/Main.java > a/Base.java",
            "a/Main.java > a/Failure.java",
            "a/Main.java > a/Marker.java",
            "a/Main.java > a/Order.java",
            "a/Main.java > a/Shape.java",
            "a/Main.java > b/Mail.java",
            "a/Main.java > b/Tools.java",
            "a/Main.java > c/Pair.java",
            "a/Main.java > c/Store.java",
            "a/Main.java > d/Deep.java",
            "a/Shape.java > a/Square.java",
            "a/Square.java > a/Shape.java",
        ]
    );
}

#[test]
fn java_and_kotlin_use_each_other() {
    assert_eq!(
        edges(&[
            (
                "Main.java",
                "package a;\nimport static b.Text.pad;\nclass Main { Item i; void f() { DatesKt.today(); } }\n",
            ),
            ("Item.kt", "package a\ndata class Item(val at: Clock)\n"),
            ("Clock.java", "package a;\nclass Clock {}\n"),
            ("dates.kt", "package a\nfun today() = 1\n"),
            // Only Java has the class for a file's functions.
            ("Odd.kt", "package a\nval x = DatesKt\n"),
            (
                "Pad.kt",
                "@file:JvmName(\"Text\")\npackage b\nfun pad() {}\n"
            ),
        ]),
        [
            "Item.kt > Clock.java",
            "Main.java > Item.kt",
            "Main.java > Pad.kt",
            "Main.java > dates.kt",
        ]
    );
}

#[test]
fn tells_the_same_name_apart() {
    assert_eq!(
        edges(&[
            // Two apps with one package.
            ("one/Config.kt", "package a\nclass Config\n"),
            ("one/Main.kt", "package a\nval c = Config()\n"),
            ("two/Config.kt", "package a\nclass Config\n"),
            ("two/Main.kt", "package a\nval c = Config()\n"),
            // Extensions of different types.
            ("m/Mail.kt", "package m\nclass Mail\nfun Mail.show() = 1\n"),
            ("m/Note.kt", "package m\nclass Note\nfun Note.show() = 1\n"),
            (
                "n/Page.kt",
                "package n\nimport m.Note\nimport m.show\nfun f(n: Note) = n.show()\n"
            ),
            (
                "n/Unsure.kt",
                "package n\nimport m.show\nfun g() = h().show()\n"
            ),
            // A script's declarations are its own.
            ("one/build.gradle.kts", "class Tool\n"),
            ("one/settings.gradle.kts", "val t = Tool()\n"),
        ]),
        [
            "n/Page.kt > m/Note.kt",
            "one/Main.kt > one/Config.kt",
            "two/Main.kt > two/Config.kt",
        ]
    );
}

#[test]
fn a_member_isnt_a_function_of_the_package() {
    assert_eq!(
        edges(&[
            // Either `graph` is this file's.
            (
                "App.kt",
                "package a\nclass App { val graph = 1 }\nval Int.graph get() = 1\n"
            ),
            (
                "Base.kt",
                "package a\nopen class Base { fun render() {}; val title = 1 }\n"
            ),
            (
                "Loose.kt",
                "package a\nfun render() {}\nval Int.title get() = 1\nfun String.trim() = 1\n"
            ),
            (
                "Page.kt",
                "package a\nclass Page : Base() { fun go() { render(); x.title; x.trim(); x.graph } }\n",
            ),
        ]),
        ["Page.kt > App.kt", "Page.kt > Base.kt"]
    );
}

#[test]
fn reads_kotlin_functions() {
    let text = r#"
package a

import b.C

@Composable
internal fun <T : Any> Header(
    title: String = "Hé, \"you\"", // the title
    onClick: (Int) -> Unit,
) where T : Shape {
    fun nested() {}
    class Local { fun hidden() {} }
}

fun List<Item>.total(): Int =
    sumOf { it.price }
        .plus(1)

val Item.label: String
    get() = "${name} fun fake() {}"
val plain = 3
val made = object : Runnable { override fun run() {} }

class Store<T> @Inject constructor(
    private val db: Db,
) : Base(db), Closeable by db {
    constructor() : this(Db()) { open() }
    val size: Int get() = when (val n = db.size) { 0 -> 1 else -> n }
    var kept: List<T> = emptyList()
        private set
    val slow by lazy { fun inner() {} }
    init { fun setup() {} }

    suspend fun load(id: Long): Result<T?>? = if (id > 0)
        db.load(id)
    else
        null
    private fun String.slug() = lowercase()
    companion object {
        fun create(): Store<*> = Store<Int>()
    }
    data class Entry(val id: Int) { fun show() {} }
}

fun interface Listener {
    fun changed(new: Int): Boolean
    fun closed()
}
enum class Tab(val at: Int) {
    Home(1) { override fun next() = Search },
    Search(2) { override fun next() = Home };
    abstract fun next(): Tab
}
object Empty
fun `does it`() = Unit
fun (() -> Unit).twice() { this(); this() }
"#;
    assert_eq!(
        signatures(text, true),
        [
            r#"Header(title: String = "Hé, \"you\"", onClick: (Int) -> Unit)"#,
            "List<Item>.total(): Int",
            "Item.label: String",
            "Store(private val db: Db)",
            "Store()",
            "Store.size: Int",
            "Store.load(id: Long): Result<T?>?",
            "Store.String.slug()",
            "Store.create(): Store<*>",
            "Store.Entry(val id: Int)",
            "Store.Entry.show()",
            "Listener.changed(new: Int): Boolean",
            "Listener.closed()",
            "Tab(val at: Int)",
            "Tab.next(): Tab",
            "does it()",
            "(() -> Unit).twice()",
        ]
    );
    let defs = definitions(text, true);
    let ends = |signature: &str, end: &str| {
        let d = defs.iter().find(|d| d.signature.starts_with(signature));
        assert!(d.unwrap().text.ends_with(end), "{d:?}");
    };
    ends("List<Item>.total", ".plus(1)");
    ends("Store.load", "null");
    ends("Store.size", "else -> n }");
    ends("Listener.changed", ": Boolean");
    ends("Listener.closed", "closed()");
    assert_eq!(defs[4].name, "Store");
}

#[test]
fn reads_java_methods() {
    let text = r#"
package a;

public final class Store<T> extends Base<T> {
    static { new Runnable() { public void run() {} }.run(); }
    private final Map<String, List<T>> all = new HashMap<>();
    private Function<T, T> f = x -> { return x; };

    @Inject
    public Store(Db db) { this.db = db; }

    @Named("a, (b") public static <K extends Comparable<K>> Map<K, T> of(final K key, T... rest)
            throws IOException, Failure {
        class Local { void hidden() {} }
        String s = "void fake() {}";
        return null;
    }
    protected abstract int[] sizes();

    interface Listener { default void changed(char c) { if (c == '}') {} } }
    record Point(int x, int y) {
        Point { check(x); }
        double length() { return 0; }
    }
    enum Tab {
        Home(1) { int next() { return 2; } },
        Search;
        Tab(int at) {}
        int next() { return 1; }
    }
    @interface Marker { String[] value() default {}; }
}
"#;
    assert_eq!(
        signatures(text, false),
        [
            "Store(Db db)",
            "Map<K, T> Store.of(final K key, T... rest)",
            "int[] Store.sizes()",
            "void Store.Listener.changed(char c)",
            "Store.Point(int x, int y)",
            "Store.Point(int x, int y)",
            "double Store.Point.length()",
            "Store.Tab(int at)",
            "int Store.Tab.next()",
            "String[] Store.Marker.value()",
        ]
    );
    assert_eq!(definitions(text, false)[0].name, "Store");
}

#[test]
fn names_what_the_code_calls() {
    let names = idents("fun `a b`() = \"${call(x)} no\".`when`(y) // z", true);
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    assert_eq!(names, ["a b", "call", "fun", "when", "x", "y"]);
}

#[test]
fn odd_input_is_fine() {
    let kotlin = "@file:JvmName(\"É\")\npackage a.b\nimport c.d as e\n@A(1) enum class É<in T>(val x: Int = 1) : B by c { X(1) { fun y() {} }, Z; companion object : Q { val (a, b) = c } }\nval List<Int>?.z: Int get() = \"é ${\"$x ${y}\"} \"\nfun <T> (T).f(a: (Int) -> T) where T : U = try { a?.b!! } catch (e: E) { this@É }\n$$\"\"\"$${a}\"\"\"\ntypealias A<T> = B\n'\\''";
    let java = "package a;\nimport static b.C.*;\n@A(b = \"é\") public record É<T>(int... x) { É { } <T> void f(int[] a) throws E { class L {} } enum Q { A(1) { }, B; } int y = '\\'', z; @interface M { int a() default 1; } }\n\"\"\"\n\\\"\"\"";
    for (text, is_kotlin) in [(kotlin, true), (java, false)] {
        for cut in (0..=text.len()).filter(|&i| text.is_char_boundary(i)) {
            for part in [&text[..cut], &text[cut..]] {
                for lang in [is_kotlin, !is_kotlin] {
                    signatures(part, lang);
                    idents(part, lang);
                }
                edges(&[("a.kt", part), ("b.java", part), ("", ""), ("c.kts", text)]);
            }
        }
    }
    edges(&[
        ("a.kt", "\u{feff}package a\nclass A"),
        (".kt", "fun a() {}"),
    ]);
    strip::strip(&"\"${".repeat(100_000), true);
}
