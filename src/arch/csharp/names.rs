//! Works out which file each name in C# code comes from.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::facts::{self, Call, Facts, Scope, TypeKind, Use, Usings};

/// How far a type's bases are followed.
const MAX_BASES: usize = 16;

/// Extension methods named like ones .NET itself adds to every collection
/// and string: a call is as likely to be one of those.
#[rustfmt::skip]
const COMMON: &[&str] = &[
    "Add", "AddRange", "Aggregate", "All", "Any", "Append", "AsReadOnly", "AsSpan", "Average",
    "Cast", "Chunk", "Clear", "Concat", "Contains", "ContainsKey", "CopyTo", "Count", "Distinct",
    "DistinctBy", "ElementAt", "EndsWith", "Equals", "Except", "First", "FirstOrDefault",
    "ForEach", "GetHashCode", "GetType", "GetValueOrDefault", "GroupBy", "Index", "IndexOf",
    "Insert", "Intersect", "Join", "Last", "LastOrDefault", "Max", "MaxBy", "Min", "MinBy",
    "OrderBy", "OrderByDescending", "Prepend", "Remove", "RemoveAll", "Replace", "Reverse",
    "Select", "SelectMany", "SequenceEqual", "Single", "SingleOrDefault", "Skip", "SkipLast",
    "SkipWhile", "Split", "StartsWith", "Substring", "Sum", "Take", "TakeLast", "TakeWhile",
    "ThenBy", "ToArray", "ToDictionary", "ToHashSet", "ToList", "ToLower", "ToString", "ToUpper",
    "Trim", "TryAdd", "TryGetValue", "Union", "Where", "Zip",
];

/// For each file, the other files it uses. `all` is every path in the tree,
/// for finding the projects.
pub fn uses(files: &BTreeMap<&str, &str>, all: &BTreeSet<String>) -> BTreeSet<(String, String)> {
    let files: Vec<File> = files
        .iter()
        .map(|(&path, &text)| (path, facts::read(text)))
        .map(|(path, facts)| File { path, facts })
        .collect();
    let world = World::new(&files, all);
    let mut edges = BTreeSet::new();
    for (at, file) in files.iter().enumerate() {
        let targets = file
            .facts
            .uses
            .iter()
            .flat_map(|u| world.used(at, u))
            .chain(file.facts.calls.iter().filter_map(|c| world.called(at, c)));
        for target in targets.filter(|&t| t != at) {
            edges.insert((file.path.to_string(), files[target].path.to_string()));
        }
    }
    edges
}

struct File<'a> {
    path: &'a str,
    facts: Facts,
}

/// A type's declaration, or one part of it.
#[derive(Debug, Clone, Copy)]
struct Decl<'a> {
    file: usize,
    kind: TypeKind,
    scope: &'a Scope,
}

/// Everything the files declare.
struct World<'a> {
    files: &'a [File<'a>],
    types: HashMap<&'a str, Vec<Decl<'a>>>,
    namespaces: HashSet<&'a str>,
    /// Each file's project, as the folder it's in.
    projects: Vec<&'a str>,
    /// Each project's `global using`s.
    globals: HashMap<&'a str, Usings>,
    /// The types with an extension method, by its name.
    extensions: HashMap<&'a str, Vec<Decl<'a>>>,
    /// The names of all the methods that aren't.
    methods: HashSet<&'a str>,
}

impl<'a> World<'a> {
    fn new(files: &'a [File<'a>], all: &BTreeSet<String>) -> Self {
        let mut world = World {
            files,
            types: HashMap::new(),
            namespaces: HashSet::new(),
            projects: projects(files, all),
            globals: HashMap::new(),
            extensions: HashMap::new(),
            methods: HashSet::new(),
        };
        for (file, f) in files.iter().enumerate() {
            let g = &f.facts.globals;
            // Without a project, the ones in a folder count in that folder.
            let project = match world.projects[file] {
                "" => folder(f.path),
                project => project,
            };
            let globals = world.globals.entry(project).or_default();
            globals.namespaces.extend(g.namespaces.iter().cloned());
            globals.types.extend(g.types.iter().cloned());
            globals.aliases.extend(g.aliases.clone());
            for scope in &f.facts.scopes {
                let Some(kind) = scope.kind else {
                    world.namespaces.extend(outward(&scope.full));
                    continue;
                };
                let decl = Decl { file, kind, scope };
                world.types.entry(&scope.full).or_default().push(decl);
                for name in &scope.extensions {
                    world.extensions.entry(name).or_default().push(decl);
                }
                world
                    .methods
                    .extend(scope.methods.iter().map(String::as_str));
            }
        }
        world
    }

    /// The files declaring the type that `u` names in `file`.
    fn used(&self, file: usize, u: &Use) -> Vec<usize> {
        let find = |path: &[String], is_type: bool| {
            if u.absolute {
                self.within("", path, file)
            } else {
                let mut lookup = Lookup::new(self, file);
                lookup.shadowed = !is_type;
                lookup.find(u.scope, path)
            }
        };
        if u.attribute
            && let Some((last, before)) = u.path.split_last()
        {
            let mut path = before.to_vec();
            path.push(format!("{last}Attribute"));
            if let Some(full) = find(&path, true) {
                return self.declaring(file, &full);
            }
        }
        find(&u.path, u.is_type).map_or(Vec::new(), |full| self.declaring(file, &full))
    }

    /// The declarations of `full` that `file` can see.
    fn visible(&self, full: &str, file: usize) -> impl Iterator<Item = &Decl<'a>> {
        let decls = self.types.get(full).map_or(&[][..], Vec::as_slice);
        decls
            .iter()
            .filter(move |d| !d.kind.file_only || d.file == file)
    }

    /// The other files that declare `full`; none when `file` does too.
    fn declaring(&self, file: usize, full: &str) -> Vec<usize> {
        let mut decls: Vec<&Decl> = self.visible(full, file).collect();
        if decls.iter().any(|d| d.file == file) {
            return Vec::new();
        }
        // Two projects can each have their own: `file`'s comes first, then
        // the nearest one's.
        let own = |d: &Decl| self.projects[d.file] == self.projects[file];
        if decls.iter().any(|d| own(d)) {
            decls.retain(|d| own(d));
        } else {
            self.keep_nearest(file, &mut decls);
            // `App.Core.Tests` tests `App.Core`, not `App.Web`.
            let tested = decls
                .iter()
                .map(|d| self.projects[d.file])
                .filter(|p| {
                    let rest = self.projects[file].strip_prefix(p);
                    !p.is_empty() && rest.is_some_and(|r| r.starts_with('.'))
                })
                .max_by_key(|p| p.len());
            if let Some(tested) = tested {
                decls.retain(|d| self.projects[d.file] == tested);
            }
            let Some(project) = decls.first().map(|d| self.projects[d.file]) else {
                return Vec::new();
            };
            if decls.iter().any(|d| self.projects[d.file] != project) {
                return Vec::new();
            }
            // The other parts of a type can be further away.
            decls = self
                .visible(full, file)
                .filter(|d| self.projects[d.file] == project)
                .collect();
        }
        if !decls.iter().all(|d| d.kind.partial) {
            self.keep_nearest(file, &mut decls);
            // In one folder they're the same type for different platforms;
            // in several there's no telling.
            let folders: BTreeSet<&str> = decls
                .iter()
                .map(|d| folder(self.files[d.file].path))
                .collect();
            if folders.len() > 1 {
                return Vec::new();
            }
        }
        decls.iter().map(|d| d.file).collect()
    }

    /// Keeps the declarations that share the most folders with `file`.
    fn keep_nearest(&self, file: usize, decls: &mut Vec<&Decl>) {
        let shared = |d: &Decl| {
            let folders = |at: usize| folder(self.files[at].path).split('/');
            folders(file)
                .zip(folders(d.file))
                .take_while(|(a, b)| a == b)
                .count()
        };
        let most = decls.iter().map(|d| shared(d)).max().unwrap_or(0);
        decls.retain(|d| shared(d) == most);
    }

    /// The type `path` names in `around`, a namespace or a type, as deep as
    /// it goes: `App.Vault.Kind` for `Vault.Kind.First` in `App`.
    fn within(&self, around: &str, path: &[String], file: usize) -> Option<String> {
        let mut full = around.to_string();
        let mut found = None;
        for part in path {
            full = join(&full, part);
            if self.visible(&full, file).next().is_some() {
                found = Some(full.clone());
            } else if found.is_some() || !self.namespaces.contains(full.as_str()) {
                break;
            }
        }
        found
    }

    /// The `global using`s that `file` sees.
    fn globals(&self, file: usize) -> impl Iterator<Item = &Usings> {
        let project = self.projects[file];
        let folders = folders_outward(folder(self.files[file].path));
        folders
            .take_while(move |f| f.len() >= project.len())
            // Without projects every folder around counts.
            .filter(move |f| project.is_empty() || *f == project)
            .filter_map(|f| self.globals.get(f))
    }

    /// The file with the extension method that `call` in `file` calls, when
    /// there's only one it can be.
    fn called(&self, file: usize, call: &Call) -> Option<usize> {
        let name = call.name.as_str();
        let found = self.extensions.get(name)?;
        if self.methods.contains(name) || COMMON.contains(&name) {
            return None;
        }
        let mut lookup = Lookup::new(self, file);
        // `Task.Run()` is a method of the type `Task`.
        if let Some(on) = &call.on
            && on.starts_with(char::is_uppercase)
            && !lookup.has_member(call.scope, on)
        {
            return None;
        }
        let (namespaces, types) = lookup.in_sight(call.scope);
        let files: BTreeSet<usize> = found
            .iter()
            .filter(|d| {
                let namespace = d.scope.full.rsplit_once('.').map_or("", |(n, _)| n);
                namespaces.contains(namespace) || types.contains(&d.scope.full)
            })
            .map(|d| d.file)
            .collect();
        (files.len() == 1).then(|| files.into_iter().next())?
    }
}

/// Looks names up from inside one file.
struct Lookup<'w, 'a> {
    world: &'w World<'a>,
    file: usize,
    /// Whether a member with the name comes before a type.
    shadowed: bool,
    /// The types whose bases are being looked up, so a loop ends.
    visited: Vec<String>,
}

impl<'w, 'a> Lookup<'w, 'a> {
    fn new(world: &'w World<'a>, file: usize) -> Self {
        Lookup {
            world,
            file,
            shadowed: false,
            visited: Vec::new(),
        }
    }

    fn scopes(&self, file: usize) -> &'w [Scope] {
        &self.world.files[file].facts.scopes
    }

    /// The full name of the type that `path` names in `scope`.
    fn find(&mut self, scope: usize, path: &[String]) -> Option<String> {
        let first = path.first()?;
        let scopes = self.scopes(self.file);
        if self.shadowed && scopes[scope].kind.is_none() && scopes[scope].members.contains(first) {
            return None;
        }
        let mut at = scope;
        loop {
            let s = &scopes[at];
            let found = if s.kind.is_some() {
                self.in_type(s, path)
            } else {
                self.in_namespace(at, path)
            };
            match found {
                Found::Type(full) => return Some(full),
                Found::Nothing => return None,
                Found::GoOn if at == 0 => return None,
                Found::GoOn => at = s.parent,
            }
        }
    }

    fn in_type(&mut self, s: &Scope, path: &[String]) -> Found {
        if s.parameters.contains(&path[0]) {
            return Found::Nothing;
        }
        let around = self.with_bases(&s.full);
        if self.shadowed && around.iter().any(|full| self.declares(full, &path[0])) {
            return Found::Nothing;
        }
        around
            .iter()
            .find_map(|full| self.world.within(full, path, self.file))
            .map_or(Found::GoOn, Found::Type)
    }

    fn declares(&self, full: &str, member: &str) -> bool {
        self.world
            .visible(full, self.file)
            .any(|d| d.scope.members.contains(member))
    }

    /// `full` and the types it extends, nearest first.
    fn with_bases(&mut self, full: &str) -> Vec<String> {
        let mut out = vec![full.to_string()];
        if self.visited.iter().any(|v| v == full) {
            return out;
        }
        self.visited.push(full.to_string());
        let mut next = 0;
        while next < out.len() && out.len() < MAX_BASES {
            let decls: Vec<Decl> = self.world.visible(&out[next], self.file).copied().collect();
            next += 1;
            for d in decls {
                for base in &d.scope.bases {
                    // Bases are named from where the type is.
                    let mut lookup = Lookup::new(self.world, d.file);
                    lookup.visited = std::mem::take(&mut self.visited);
                    let found = lookup.find(d.scope.parent, base);
                    self.visited = lookup.visited;
                    out.extend(found.filter(|f| !out.contains(f)));
                }
            }
        }
        self.visited.pop();
        out
    }

    fn in_namespace(&mut self, at: usize, path: &[String]) -> Found {
        let scopes = self.scopes(self.file);
        let s = &scopes[at];
        let usings: Vec<&Usings> = if at == 0 {
            let globals = self.world.globals(self.file);
            std::iter::once(&s.usings).chain(globals).collect()
        } else {
            vec![&s.usings]
        };
        if let Some(target) = usings.iter().find_map(|u| u.aliases.get(&path[0])) {
            let path: Vec<String> = target.iter().chain(&path[1..]).cloned().collect();
            // What it stands for isn't an alias itself.
            return self
                .around(at, |around| self.world.within(around, &path, self.file))
                .map_or(Found::Nothing, Found::Type);
        }
        // `namespace A.B` is in `A` too; the scope outside has the rest.
        let outside = if at == 0 { "" } else { &scopes[s.parent].full };
        for around in outward(&s.full).filter(|n| at == 0 || n.len() > outside.len()) {
            if let Some(full) = self.world.within(around, path, self.file) {
                return Found::Type(full);
            }
            let full = join(around, &path[0]);
            if path.len() > 1 && self.world.namespaces.contains(full.as_str()) {
                // A namespace by that name hides the ones further out.
                return Found::Nothing;
            }
            if around.len() == s.full.len()
                && let Some(full) = self.through(at, &usings, path)
            {
                return Found::Type(full);
            }
        }
        Found::GoOn
    }

    /// What `path` names in what `usings`, in the scope `at`, bring in.
    fn through(&self, at: usize, usings: &[&Usings], path: &[String]) -> Option<String> {
        let world = self.world;
        let mut found = BTreeSet::new();
        for u in usings {
            for namespace in &u.namespaces {
                let namespace = self.namespace(at, namespace);
                // It brings in the types, not the namespaces inside.
                let first = join(&namespace, &path[0]);
                if world.visible(&first, self.file).next().is_some() {
                    found.extend(world.within(&namespace, path, self.file));
                }
            }
            for ty in &u.types {
                let full = self.around(at, |around| world.within(around, ty, self.file));
                found.extend(full.and_then(|full| world.within(&full, path, self.file)));
            }
        }
        // More than one won't compile, so one isn't really in sight, like a
        // namespace two projects share.
        let own = |full: &String| {
            world
                .visible(full, self.file)
                .any(|d| world.projects[d.file] == world.projects[self.file])
        };
        let first = found.iter().find(|f| own(f)).or(found.first());
        first.cloned()
    }

    /// The first of `find`'s answers for the namespaces around the scope
    /// `at`, innermost first.
    fn around<T>(&self, at: usize, find: impl Fn(&str) -> Option<T>) -> Option<T> {
        outward(&self.scopes(self.file)[at].full).find_map(find)
    }

    /// The full name of the namespace a `using` in the scope `at` is for:
    /// one inside a namespace can leave that out.
    fn namespace(&self, at: usize, name: &str) -> String {
        self.around(at, |around| {
            Some(join(around, name)).filter(|full| self.world.namespaces.contains(full.as_str()))
        })
        .unwrap_or_else(|| name.to_string())
    }

    /// Whether something called `name` is declared in the types around
    /// `scope` or what they extend.
    fn has_member(&mut self, scope: usize, name: &str) -> bool {
        let scopes = self.scopes(self.file);
        let mut at = scope;
        loop {
            let s = &scopes[at];
            if s.members.contains(name) {
                return true;
            }
            if s.kind.is_some()
                && self
                    .with_bases(&s.full)
                    .iter()
                    .any(|full| self.declares(full, name))
            {
                return true;
            }
            if at == 0 {
                return false;
            }
            at = s.parent;
        }
    }

    /// The namespaces whose types, and the types whose members, go by their
    /// own name in `scope`.
    fn in_sight(&self, scope: usize) -> (HashSet<String>, HashSet<String>) {
        let scopes = self.scopes(self.file);
        let mut namespaces = HashSet::from([String::new()]);
        let mut types = HashSet::new();
        let mut at = scope;
        loop {
            let s = &scopes[at];
            if s.kind.is_none() {
                namespaces.extend(outward(&s.full).map(str::to_string));
            }
            let globals = self.world.globals(self.file).filter(|_| at == 0);
            for u in std::iter::once(&s.usings).chain(globals) {
                namespaces.extend(u.namespaces.iter().map(|n| self.namespace(at, n)));
                types.extend(u.types.iter().filter_map(|ty| {
                    self.around(at, |around| self.world.within(around, ty, self.file))
                }));
            }
            if at == 0 {
                return (namespaces, types);
            }
            at = s.parent;
        }
    }
}

enum Found {
    Type(String),
    /// It's something else, so there's no point looking further out.
    Nothing,
    GoOn,
}

fn join(around: &str, name: &str) -> String {
    if around.is_empty() {
        name.to_string()
    } else {
        format!("{around}.{name}")
    }
}

/// `A.B.C`, `A.B`, `A` and the empty name around them all.
fn outward(full: &str) -> impl Iterator<Item = &str> {
    let shorter = full.rmatch_indices('.').map(|(at, _)| &full[..at]);
    let last = (!full.is_empty()).then_some("");
    std::iter::once(full).chain(shorter).chain(last)
}

/// The folder `path` is in; empty at the top.
fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// `folder` and the folders around it, the top one, empty, last.
fn folders_outward(folder: &str) -> impl Iterator<Item = &str> {
    let shorter = folder.rmatch_indices('/').map(|(at, _)| &folder[..at]);
    let last = (!folder.is_empty()).then_some("");
    std::iter::once(folder).chain(shorter).chain(last)
}

/// Each file's project: the closest folder around it with a `.csproj`, or a
/// Unity `.asmdef`. Empty for none.
fn projects<'a>(files: &[File<'a>], all: &BTreeSet<String>) -> Vec<&'a str> {
    let roots: HashSet<&str> = all
        .iter()
        .filter(|p| p.ends_with(".csproj") || p.ends_with(".asmdef"))
        .map(|p| folder(p))
        .collect();
    files
        .iter()
        .map(|f| {
            folders_outward(folder(f.path))
                .find(|f| roots.contains(f))
                .unwrap_or("")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The edges between `files`, as `A -> B` without the extensions.
    fn edges(files: &[(&str, &str)], others: &[&str]) -> Vec<String> {
        let all = files
            .iter()
            .map(|(p, _)| p)
            .chain(others)
            .map(|p| p.to_string())
            .collect();
        let name = |p: &str| p.trim_end_matches(".cs").to_string();
        uses(&files.iter().copied().collect(), &all)
            .iter()
            .map(|(a, b)| format!("{} -> {}", name(a), name(b)))
            .collect()
    }

    #[test]
    fn looks_in_the_namespaces_around_and_the_usings() {
        let found = edges(
            &[
                (
                    "Domain/Item.cs",
                    "namespace App.Domain;\npublic record Item(string Name);\n",
                ),
                (
                    "Domain/Kind.cs",
                    "namespace App.Domain { public enum Kind { Item, Store } }",
                ),
                // Another namespace's `Item`, which only it means.
                (
                    "Web/Item.cs",
                    "namespace App.Web;\nclass Item { }\nclass Page { Item item; }",
                ),
                // The namespaces around need no `using`.
                (
                    "Domain/Rules/Check.cs",
                    "namespace App.Domain.Rules;\nclass Check { bool Run(Item i) => true; }",
                ),
                (
                    "Api/A.cs",
                    "using App.Domain;\nclass A { Item? item; Check check; }",
                ),
                // Nothing brings `Item` in, and names in comments and
                // strings don't count.
                (
                    "Api/B.cs",
                    "using System;\n// App.Domain.Item\nclass B { Item item; string s = \"App.Domain.Kind\"; }",
                ),
                (
                    "Api/C.cs",
                    "class C { object o = new App.Domain.Item(\"\"); string s = $\"{App.Domain.Kind.Item}\"; }",
                ),
                (
                    "Api/D.cs",
                    "namespace App.Api { using Domain; class D { Kind k; } }",
                ),
                (
                    "Api/E.cs",
                    "using It = App.Domain.Item;\nusing Kind = System.Kind;\nclass E { It it; Kind k; }",
                ),
                (
                    "Api/F.cs",
                    "using D = App.Domain;\nclass F { D.Kind k; global::App.Domain.Item i; }",
                ),
            ],
            &[],
        );
        assert_eq!(
            found,
            [
                "Api/A -> Domain/Item",
                "Api/C -> Domain/Item",
                "Api/C -> Domain/Kind",
                "Api/D -> Domain/Kind",
                "Api/E -> Domain/Item",
                "Api/F -> Domain/Item",
                "Api/F -> Domain/Kind",
                "Domain/Rules/Check -> Domain/Item",
            ]
        );
    }

    #[test]
    fn members_and_labels_with_a_types_name_are_not_the_type() {
        let found = edges(
            &[
                (
                    "Vault.cs",
                    "class Vault { public static Vault Open() => new(); }",
                ),
                ("IVault.cs", "interface IVault { }"),
                // The property's type isn't the class.
                (
                    "A.cs",
                    "class A { IVault Vault { get; } void Go() { Vault.Close(); F(Vault: 1); } }",
                ),
                ("B.cs", "class B : A { void Go() { Vault.Close(); } }"),
                ("C.cs", "class C { Vault Vault { get; } }"),
                ("D.cs", "class D { D() { Vault.Open(); } }"),
                (
                    "E.cs",
                    "class E { void Vault() { Vault(); x.Vault(); } object o = new { Vault = 1 }; }",
                ),
                ("F.cs", "class F<Vault> { Vault v; }"),
                (
                    "G.cs",
                    "enum G { Vault }\nclass H { G g = G.Vault; bool B => g is { Vault: 1 }; }",
                ),
                // It has a member by that name, but only a type fits here.
                ("I.cs", "class I { int Vault; object o = new Vault(); }"),
            ],
            &[],
        );
        assert_eq!(
            found,
            [
                "A -> IVault",
                "B -> A",
                "C -> Vault",
                "D -> Vault",
                "I -> Vault"
            ]
        );
    }

    #[test]
    fn nested_generic_and_partial_types() {
        let found = edges(
            &[
                (
                    "Vault.cs",
                    "namespace App;\npublic partial class Vault { public class Entry { } }",
                ),
                (
                    "Vault.Rows.cs",
                    "namespace App;\npartial class Vault { Entry e; enum Row { } }",
                ),
                ("A.cs", "using App;\nclass A { Vault.Entry e; }"),
                ("Result.cs", "namespace App;\nclass Result { }"),
                ("ResultOf.cs", "namespace App;\nclass Result<T> { }"),
                ("B.cs", "using App;\nclass B { Result<int> r; }"),
                (
                    "C.cs",
                    "using App;\nclass C { object o = Result.Ok(typeof(int)); }",
                ),
                // Types nested in what it extends go by their own name.
                ("D.cs", "using App;\nclass D : Vault { Entry e; }"),
                ("Secret.cs", "file class Hidden { }\nclass Secret { }"),
                ("E.cs", "class E : E { Hidden h; Secret s; }"),
            ],
            &[],
        );
        assert_eq!(
            found,
            [
                "A -> Vault",
                "B -> ResultOf",
                "C -> Result",
                "D -> Vault.Rows",
                "D -> Vault",
                "E -> Secret",
                // A part names what another part has in it.
                "Vault.Rows -> Vault",
            ]
        );
    }

    #[test]
    fn global_usings_and_equal_names_stay_in_their_project() {
        let found = edges(
            &[
                (
                    "One/Usings.cs",
                    "global using App.Shared;\nglobal using Id = App.Shared.Key;",
                ),
                ("One/Sub/A.cs", "class A { Clock c; Id id; Config config; }"),
                ("One/Config.cs", "class Config { }"),
                ("Two/A.cs", "class B { Clock c; Config config; }"),
                ("Two/Config.cs", "class Config { }"),
                ("Three/C.cs", "class C { Config config; }"),
                ("Shared/Clock.cs", "namespace App.Shared; class Clock { }"),
                ("Shared/Key.cs", "namespace App.Shared; class Key { }"),
            ],
            &["One/One.csproj", "Two/Two.csproj", "Three/Three.csproj"],
        );
        assert_eq!(
            found,
            [
                "One/Sub/A -> One/Config",
                "One/Sub/A -> Shared/Clock",
                "One/Sub/A -> Shared/Key",
                "One/Usings -> Shared/Key",
                "Two/A -> Two/Config",
            ]
        );
        // `Three` can't tell which `Config` it means, but tests can.
        let found = edges(
            &[
                ("App/Config.cs", "class Config { }"),
                ("App.Web/Config.cs", "class Config { }"),
                ("App.Web.Tests/A.cs", "class A { Config config; }"),
            ],
            &["App/A.csproj", "App.Web/B.csproj", "App.Web.Tests/C.csproj"],
        );
        assert_eq!(found, ["App.Web.Tests/A -> App.Web/Config"]);
    }

    #[test]
    fn attributes_statics_and_extension_methods() {
        let found = edges(
            &[
                (
                    "Attr.cs",
                    "namespace App;\nclass AuditAttribute : Attribute { }",
                ),
                ("Audit.cs", "namespace App;\nclass Audit { }"),
                (
                    "A.cs",
                    "using App;\n[Serializable, Audit(\"x\")]\nclass A { [return: Audit] int F() => 1; }",
                ),
                (
                    "Ext.cs",
                    "namespace App.Ext;\nstatic class Ext {\n    public static void Shout(this string s) { }\n    public static int Max(this Audit s) => 1;\n    extension(string s) { public void Whisper() { } }\n}",
                ),
                (
                    "B.cs",
                    "using App.Ext;\nclass B { void F(string s) { s?.Shout(); s.Max(); } }",
                ),
                // No `using`, so it's another `Shout`; nor on a type.
                ("C.cs", "class C { void F(string s) { s.Shout(); } }"),
                (
                    "D.cs",
                    "using App.Ext;\nclass D { void F() { Horn.Shout(); } }",
                ),
                ("E.cs", "using static App.Ext.Ext;\nclass E { }"),
                (
                    "F.cs",
                    "namespace App.Ext.Sub;\nclass F { void G() { \"\".Whisper(); } }",
                ),
            ],
            &[],
        );
        assert_eq!(
            found,
            [
                "A -> Attr",
                "B -> Ext",
                "E -> Ext",
                "Ext -> Audit",
                "F -> Ext"
            ]
        );
    }

    #[test]
    fn odd_input_is_fine() {
        let whole = "global using é.A; using static B; namespace é.B { [A(\"é\")] partial class Ñ<T>(int a) : B(a), global::C { delegate T D<U>(U u); extension(Ñ<T> n) { void X() => a.b<int>(); } enum E : byte { A, B } } }";
        for end in (0..=whole.len()).filter(|&i| whole.is_char_boundary(i)) {
            edges(
                &[("a.cs", &whole[..end]), ("b.cs", &whole[end..])],
                &["a.csproj"],
            );
        }
        for text in [
            "",
            "}",
            "{",
            ")",
            "class",
            "using",
            "using X =",
            "namespace",
            "a.",
            ".",
            "@",
            "[",
            "<",
            "a<",
        ] {
            edges(&[("a.cs", text)], &[]);
        }
        // Types that extend each other.
        edges(&[("a.cs", "class A : B { C.D c; } class B : A { }")], &[]);
    }
}
