//! Ruby: which files a file uses, by the constants it names. Rails loads
//! files by the classes in them, so a constant is mostly all there is to go
//! by; `require` and `require_relative` count too, when they name a file of
//! the project. Methods aren't followed on their own: without running the
//! code, nothing says which class a call lands on.

mod lexer;
mod reader;

use std::collections::{BTreeMap, BTreeSet, HashMap};

pub(super) use reader::idents;
use reader::{File, Name, Require};

pub const EXTENSIONS: &[&str] = &["rb", "rake", "gemspec"];

/// The functions `text` defines.
pub(super) fn definitions(text: &str) -> Vec<super::functions::Def> {
    reader::read(text).defs
}

/// How much a file has to say about a constant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Weight {
    /// Opens a module or class only to put others in it, as every file of
    /// `MyApp` does with `module MyApp`.
    Namespace,
    /// Has nothing in it, or only constants.
    Bare,
    /// Gives it methods, a superclass or a value.
    Defined,
}

/// A file's say in a constant.
#[derive(Debug, Clone, Copy)]
struct Declaration {
    file: usize,
    weight: Weight,
    /// Whether it's a `module`, which files share more than classes.
    module: bool,
    superclass: bool,
}

/// Ruby's own classes and modules, and its library's everyday ones. A
/// project opens them to add a method or two, which doesn't make every
/// `String.new` a use of that file.
const BUILT_IN: &[&str] = &[
    "Array",
    "BasicObject",
    "BigDecimal",
    "Binding",
    "CGI",
    "CSV",
    "Class",
    "Comparable",
    "Complex",
    "Data",
    "Date",
    "DateTime",
    "Dir",
    "ENV",
    "ERB",
    "Encoding",
    "Enumerable",
    "Enumerator",
    "Exception",
    "FalseClass",
    "Fiber",
    "File",
    "FileUtils",
    "Float",
    "GC",
    "Hash",
    "IO",
    "Integer",
    "JSON",
    "Kernel",
    "Logger",
    "Marshal",
    "MatchData",
    "Math",
    "Method",
    "Module",
    "Monitor",
    "Mutex",
    "NilClass",
    "Numeric",
    "Object",
    "ObjectSpace",
    "OpenStruct",
    "Pathname",
    "Proc",
    "Process",
    "Queue",
    "Ractor",
    "Random",
    "Range",
    "Rational",
    "Regexp",
    "RuntimeError",
    "Set",
    "Signal",
    "StandardError",
    "String",
    "StringIO",
    "Struct",
    "Symbol",
    "Tempfile",
    "Thread",
    "Time",
    "Timeout",
    "TrueClass",
    "URI",
    "UnboundMethod",
    "YAML",
];

/// All the files, read and put together.
struct Project<'a> {
    paths: Vec<&'a str>,
    files: Vec<File>,
    /// Per file, each of its scopes' full name, like `MyApp::Mail`.
    scopes: Vec<Vec<String>>,
    declared: HashMap<String, Vec<Declaration>>,
    /// The classes and modules each one takes constants from.
    ancestors: HashMap<String, Vec<String>>,
    /// Per file, the files it requires.
    requires: Vec<BTreeSet<&'a str>>,
}

/// For each file, the other files it uses. `all` is every path there is,
/// for following requires.
pub fn uses(files: &BTreeMap<&str, &str>, all: &BTreeSet<String>) -> BTreeSet<(String, String)> {
    let project = Project::read(files, all);
    let mut edges = BTreeSet::new();
    for (i, file) in project.files.iter().enumerate() {
        let mut used: BTreeSet<&str> = project.requires[i].clone();
        for name in &file.names {
            if let Some(full) = project.resolve(i, name)
                && let Some(target) = project.home(i, &full, false)
            {
                used.insert(project.paths[target]);
            }
        }
        // A class opened again to add to it needs the one it adds to.
        for (scope, full) in file.scopes.iter().zip(&project.scopes[i]) {
            if scope.class
                && scope.body
                && scope.superclass.is_none()
                && let Some(target) = project.home(i, full, true)
            {
                used.insert(project.paths[target]);
            }
        }
        let path = project.paths[i];
        edges.extend(
            used.into_iter()
                .filter(|to| *to != path)
                .map(|to| (path.to_string(), to.to_string())),
        );
    }
    edges
}

impl<'a> Project<'a> {
    fn read(files: &BTreeMap<&'a str, &str>, all: &'a BTreeSet<String>) -> Self {
        let paths: Vec<&str> = files.keys().copied().collect();
        let mut by_name: HashMap<&str, Vec<&str>> = HashMap::new();
        for path in all {
            by_name.entry(file_name(path)).or_default().push(path);
        }
        let files: Vec<File> = files.values().map(|text| reader::read(text)).collect();
        let requires = files
            .iter()
            .zip(&paths)
            .map(|(f, path)| {
                f.requires
                    .iter()
                    .filter_map(|r| required(path, r, all, &by_name))
                    .collect()
            })
            .collect();
        let mut project = Project {
            paths,
            files,
            scopes: Vec::new(),
            declared: HashMap::new(),
            ancestors: HashMap::new(),
            requires,
        };
        // `class Foo::Bar` inside a module depends on where `Foo` is, so the
        // names found once are looked at again.
        for _ in 0..2 {
            project.scopes = (0..project.files.len())
                .map(|i| project.scope_names(i))
                .collect();
            project.declared = project.declarations();
        }
        project.ancestors = project.all_ancestors();
        project
    }

    fn scope_names(&self, file: usize) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for scope in &self.files[file].scopes {
            let name = self.declared_name(&scope.name, &self.files[file], &names);
            names.push(name);
        }
        names
    }

    /// The full name of what `name` declares, in a file whose scopes have
    /// the full names `scopes`.
    fn declared_name(&self, name: &Name, file: &File, scopes: &[String]) -> String {
        let path = name.path.join("::");
        let Some(scope) = name.scope.filter(|_| !name.rooted) else {
            return path;
        };
        if name.path.len() == 1 {
            return format!("{}::{path}", scopes[scope]);
        }
        nesting(file, scope)
            .map(|s| format!("{}::{path}", scopes[s]))
            .find(|full| {
                let head = &full[..full.len() - path.len() + name.path[0].len()];
                self.declared.contains_key(head)
            })
            .unwrap_or(path)
    }

    fn declarations(&self) -> HashMap<String, Vec<Declaration>> {
        let mut declared: HashMap<String, Vec<Declaration>> = HashMap::new();
        let mut add = |name: String, new: Declaration| {
            if BUILT_IN.contains(&name.as_str()) {
                return;
            }
            let list = declared.entry(name).or_default();
            match list.last_mut().filter(|d| d.file == new.file) {
                // Opened twice in one file.
                Some(same) => {
                    same.weight = same.weight.max(new.weight);
                    same.superclass |= new.superclass;
                }
                None => list.push(new),
            }
        };
        for (i, file) in self.files.iter().enumerate() {
            for (scope, full) in file.scopes.iter().zip(&self.scopes[i]) {
                let weight = if scope.body {
                    Weight::Defined
                } else if scope.nested && !scope.constants {
                    Weight::Namespace
                } else {
                    Weight::Bare
                };
                add(
                    full.clone(),
                    Declaration {
                        file: i,
                        weight,
                        module: !scope.class,
                        superclass: scope.superclass.is_some(),
                    },
                );
            }
            for name in &file.constants {
                add(
                    self.declared_name(name, file, &self.scopes[i]),
                    Declaration {
                        file: i,
                        weight: Weight::Defined,
                        module: false,
                        superclass: false,
                    },
                );
            }
        }
        declared
    }

    fn all_ancestors(&self) -> HashMap<String, Vec<String>> {
        let mut ancestors: HashMap<String, Vec<String>> = HashMap::new();
        for (i, file) in self.files.iter().enumerate() {
            for (scope, full) in file.scopes.iter().zip(&self.scopes[i]) {
                // Ruby looks in the last one included first.
                for name in scope.mixins.iter().rev().chain(&scope.superclass) {
                    if let Some(from) = self.resolve(i, name)
                        && from != *full
                    {
                        ancestors.entry(full.clone()).or_default().push(from);
                    }
                }
            }
        }
        ancestors
    }

    /// `part` in `scope`, or in what it inherits from.
    fn member(&self, scope: &str, part: &str) -> Option<String> {
        let mut seen: Vec<&str> = vec![scope];
        let mut i = 0;
        while let Some(&scope) = seen.get(i) {
            let full = format!("{scope}::{part}");
            if self.declared.contains_key(&full) {
                return Some(full);
            }
            for from in self.ancestors.get(scope).into_iter().flatten() {
                if !seen.contains(&from.as_str()) {
                    seen.push(from);
                }
            }
            i += 1;
        }
        None
    }

    /// The full name of what `name` is in `file`, as Ruby looks it up: in
    /// the modules and classes around, innermost first, then in what the
    /// innermost inherits, then on its own.
    fn resolve(&self, file: usize, name: &Name) -> Option<String> {
        let head = name.path.first()?;
        let around: Vec<&String> = name
            .scope
            .filter(|_| !name.rooted)
            .into_iter()
            .flat_map(|scope| nesting(&self.files[file], scope))
            .map(|s| &self.scopes[file][s])
            .collect();
        let mut full = around
            .iter()
            .map(|scope| format!("{scope}::{head}"))
            .find(|full| self.declared.contains_key(full))
            .or_else(|| self.member(around.first()?, head))
            .or_else(|| self.declared.contains_key(head).then(|| head.clone()))?;
        for part in &name.path[1..] {
            match self.member(&full, part) {
                Some(longer) => full = longer,
                // `MyApp::Gone` says nothing about the files of `MyApp`;
                // `Mail::GONE` is still the class's.
                None if self.declared[&full].iter().any(|d| d.module) => return None,
                None => break,
            }
        }
        Some(full)
    }

    /// The file that `full` lives in, as seen from `user`; none when it's
    /// the user's own, or nothing tells the files declaring it apart. With
    /// `reopened`, the user adds to it, and the file it adds to is wanted.
    fn home(&self, user: usize, full: &str, reopened: bool) -> Option<usize> {
        let declarations = self.declared.get(full)?;
        let path = self.paths[user];
        let own = declarations.iter().find(|d| d.file == user);
        if !reopened && own.is_some_and(|d| d.weight > Weight::Namespace) {
            return None;
        }
        // Code doesn't use what its tests declare.
        let mut left: Vec<Declaration> = declarations
            .iter()
            .filter(|d| d.file != user && (in_tests(path) || !in_tests(self.paths[d.file])))
            .copied()
            .collect();
        let named_for = |d: &Declaration| named_for(self.paths[d.file], full);
        if left.iter().any(|d| d.weight > Weight::Namespace) {
            left.retain(|d| d.weight > Weight::Namespace);
        }
        if let (true, Some(own)) = (reopened, own) {
            let main = |d: &Declaration| (d.superclass, named_for(d));
            left.retain(|d| {
                d.weight == Weight::Defined
                    && (main(d) > main(own)
                        || main(d) == main(own)
                            && d.superclass | (named_for(d) > (0, 0))
                            && holds(self.paths[d.file], path))
            });
        }
        if left.len() > 1 {
            let required = |d: &Declaration| self.requires[user].contains(self.paths[d.file]);
            keep_best(&mut left, named_for);
            keep_best(&mut left, required);
            // Several files sharing a module, none of them named for it.
            if left
                .iter()
                .any(|d| d.module && named_for(d) == (0, 0) && !required(d))
            {
                return None;
            }
            keep_best(&mut left, |d| d.superclass);
            keep_best(&mut left, |d| d.weight);
            keep_best(&mut left, |d| shared_folders(path, self.paths[d.file]));
            // `mail.rb` before `extend/mail.rb`.
            let paths: Vec<&str> = left.iter().map(|d| self.paths[d.file]).collect();
            if let Some(d) = left
                .iter()
                .find(|d| paths.iter().all(|p| holds(self.paths[d.file], p)))
            {
                return Some(d.file);
            }
        }
        match left.as_slice() {
            [only] => Some(only.file),
            _ => None,
        }
    }
}

/// `scope` and the ones around it, innermost first.
fn nesting(file: &File, scope: usize) -> impl Iterator<Item = usize> {
    std::iter::successors(Some(scope), |&s| file.scopes[s].name.scope)
}

fn keep_best<K: Ord>(left: &mut Vec<Declaration>, key: impl Fn(&Declaration) -> K) {
    if let Some(best) = left.iter().map(&key).max() {
        left.retain(|d| key(d) == best);
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// Whether `path` is in the folder `other` is in, or deeper.
fn holds(other: &str, path: &str) -> bool {
    let folder = folder(other);
    folder.is_empty()
        || path
            .strip_prefix(folder)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn in_tests(path: &str) -> bool {
    folder(path)
        .split('/')
        .any(|part| matches!(part, "spec" | "test" | "tests" | "features"))
}

/// How many folders `a` and `b` have in common.
fn shared_folders(a: &str, b: &str) -> usize {
    let parts = |p: &'_ str| -> Vec<String> { folder(p).split('/').map(String::from).collect() };
    parts(a)
        .iter()
        .zip(&parts(b))
        .take_while(|(a, b)| a == b)
        .count()
}

/// How many parts of `full` the file at `path` is named for: two for
/// `MyApp::HTMLPage` in `lib/my_app/html_page.rb`. And of what it's in,
/// whose file is the next best place for it.
fn named_for(path: &str, full: &str) -> (usize, usize) {
    let stem = path.rsplit_once('.').map_or(path, |(stem, _)| stem);
    let plain = |name: &str| name.replace(['_', '-'], "").to_lowercase();
    let matching = |name: &str| {
        stem.rsplit('/')
            .zip(name.rsplit("::"))
            .take_while(|(file, name)| plain(file) == plain(name))
            .count()
    };
    let outer = full
        .rsplit_once("::")
        .map_or(0, |(outer, _)| matching(outer));
    (matching(full), outer)
}

/// The file `require` gets in `path`, if it's one of the project's.
fn required<'a>(
    path: &str,
    require: &Require,
    all: &'a BTreeSet<String>,
    by_name: &HashMap<&str, Vec<&'a str>>,
) -> Option<&'a str> {
    let mut wanted = require.path.clone();
    if !wanted.ends_with(".rb") {
        wanted.push_str(".rb");
    }
    if require.relative {
        let mut parts: Vec<&str> = folder(path).split('/').filter(|p| !p.is_empty()).collect();
        for part in wanted.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop()?;
                }
                _ => parts.push(part),
            }
        }
        return all.get(&parts.join("/")).map(String::as_str);
    }
    // Ruby looks in the folders it's told to, which the files don't say:
    // `lib`, by custom. Only where there's no such folder is any one around
    // the file tried, and only for a path long enough not to be a gem's.
    let is_root = |root: &str| matches!(file_name(root), "lib" | "spec" | "test");
    let mut around = path.match_indices('/').map(|(at, _)| &path[..at]);
    let customary = around.any(is_root);
    let mut found: Vec<&str> = by_name
        .get(file_name(&wanted))?
        .iter()
        .copied()
        .filter(|file| {
            let Some(root) = file.strip_suffix(wanted.as_str()) else {
                return false;
            };
            match root.strip_suffix('/') {
                Some(root) if is_root(root) => true,
                Some(_) => !customary && wanted.contains('/') && path.starts_with(root),
                None => root.is_empty() && !customary && wanted.contains('/'),
            }
        })
        .collect();
    let nearest = found.iter().map(|f| shared_folders(path, f)).max()?;
    found.retain(|f| shared_folders(path, f) == nearest);
    match found.as_slice() {
        [only] => Some(only),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edges(files: &[(&str, &str)]) -> Vec<String> {
        let files: BTreeMap<&str, &str> = files.iter().copied().collect();
        let all = files.keys().map(|p| p.to_string()).collect();
        uses(&files, &all)
            .into_iter()
            .map(|(a, b)| format!("{a} > {b}"))
            .collect()
    }

    #[test]
    fn constants_link_a_rails_app() {
        let found = edges(&[
            (
                "app/models/user.rb",
                "class User < ApplicationRecord\n  include Named\n  has_many :posts\nend\n",
            ),
            (
                "app/models/post.rb",
                "class Post < ApplicationRecord\n  LIMIT = 3\n  def user = User.find(1)\nend\n",
            ),
            (
                "app/models/application_record.rb",
                "class ApplicationRecord < ActiveRecord::Base\nend\n",
            ),
            (
                "app/models/concerns/named.rb",
                "module Named\n  def name = 'Post'\nend\n",
            ),
            // Its own `Post`, not the model's; a comment, a symbol and a key.
            (
                "app/services/admin/report.rb",
                "module Admin\n  class Report\n    Post = Struct.new(:x)\n    # User\n    def go(x) = Post.new([:User, { User: 1 }, \"User #{Named}\"])\n  end\nend\n",
            ),
            (
                "app/controllers/posts_controller.rb",
                "class PostsController\n  def index\n    render Post::LIMIT, ::User, Admin::Report.new\n    Admin::Missing\n    x.User; User()\n  end\nend\n",
            ),
            // Only tests use what tests declare.
            (
                "spec/models/post_spec.rb",
                "class User; def fake; end; end\ndescribe Post do\nend\n",
            ),
        ]);
        assert_eq!(
            found,
            [
                "app/controllers/posts_controller.rb > app/models/post.rb",
                "app/controllers/posts_controller.rb > app/models/user.rb",
                "app/controllers/posts_controller.rb > app/services/admin/report.rb",
                "app/models/post.rb > app/models/application_record.rb",
                "app/models/post.rb > app/models/user.rb",
                "app/models/user.rb > app/models/application_record.rb",
                "app/models/user.rb > app/models/concerns/named.rb",
                "app/services/admin/report.rb > app/models/concerns/named.rb",
                "spec/models/post_spec.rb > app/models/post.rb",
                "spec/models/post_spec.rb > app/models/user.rb",
            ]
        );
    }

    #[test]
    fn names_are_looked_up_from_the_inside_out() {
        let found = edges(&[
            ("lib/a.rb", "module A\n  class Item; def x; end; end\nend\n"),
            (
                "lib/a/b.rb",
                "module A::B\n  class Item; def x; end; end\nend\n",
            ),
            ("lib/item.rb", "class Item; def x; end; end\n"),
            (
                "lib/one.rb",
                "module A\n  module B\n    class One; def x = Item; end\n  end\nend\n",
            ),
            (
                "lib/two.rb",
                "module A\n  class Two; def x = Item; end\nend\n",
            ),
            // `A` isn't looked in for `class A::Three`.
            ("lib/three.rb", "class A::Three\n  def x = Item\nend\n"),
            (
                "lib/four.rb",
                "module A\n  class Four; def x = ::Item; end\nend\n",
            ),
            // `Item` comes with what it inherits or includes.
            (
                "lib/base.rb",
                "class Base\n  Part = 1\n  class Item; def x; end; end\nend\n",
            ),
            ("lib/middle.rb", "class Middle < Base; end\n"),
            (
                "lib/five.rb",
                "class Five < Middle\n  def x = [Item, Five::Part]\nend\n",
            ),
        ]);
        assert_eq!(
            found,
            [
                "lib/five.rb > lib/base.rb",
                "lib/five.rb > lib/middle.rb",
                "lib/four.rb > lib/item.rb",
                "lib/middle.rb > lib/base.rb",
                "lib/one.rb > lib/a/b.rb",
                "lib/three.rb > lib/item.rb",
                "lib/two.rb > lib/a.rb",
            ]
        );
    }

    #[test]
    fn sharing_a_namespace_links_nothing() {
        let found = edges(&[
            (
                "lib/my_app.rb",
                "require \"json\"\nrequire \"my_app/client\"\nmodule MyApp\n  def self.root = 1\nend\n",
            ),
            (
                "lib/my_app/client.rb",
                "module MyApp\n  class Client\n    def go = MyApp.root\n  end\nend\n",
            ),
            (
                "lib/my_app/version.rb",
                "module MyApp\n  VERSION = '1'\n  private_constant :VERSION\nend\n",
            ),
            (
                "lib/my_app/json.rb",
                "module MyApp\n  module JSON; def x; end; end\nend\n",
            ),
            (
                "lib/my_app/error.rb",
                "module MyApp\n  class Error < StandardError; end\n  class Other < Error; end\nend\n",
            ),
            // `Mixin` lives in the file of what it's in.
            (
                "lib/my_app/output.rb",
                "module MyApp::Output\n  module Mixin; def x; end; end\nend\n",
            ),
            (
                "lib/my_app/output/more.rb",
                "module MyApp::Output\n  module Mixin; def y; end; end\nend\n",
            ),
            (
                "lib/show.rb",
                "require 'my_app/output/more'\ninclude MyApp::Output::Mixin\n",
            ),
            // Two files share `Tasks`, and nothing says which is meant.
            ("lib/tasks_one.rb", "module Tasks\n  def one; end\nend\n"),
            ("lib/tasks_two.rb", "module Tasks\n  def two; end\nend\n"),
            ("lib/run.rb", "include Tasks\n"),
            (
                "my_app.gemspec",
                "require_relative 'lib/my_app/version'\nx = MyApp::VERSION\n",
            ),
        ]);
        assert_eq!(
            found,
            [
                "lib/my_app.rb > lib/my_app/client.rb",
                "lib/my_app/client.rb > lib/my_app.rb",
                "lib/show.rb > lib/my_app/output.rb",
                "lib/show.rb > lib/my_app/output/more.rb",
                "my_app.gemspec > lib/my_app/version.rb",
            ]
        );
    }

    #[test]
    fn a_class_opened_again_uses_the_first_one() {
        let found = edges(&[
            ("lib/mail.rb", "class Mail < Base\n  def send; end\nend\n"),
            (
                "lib/extend/mail.rb",
                "class Mail\n  def later = Mail.new\nend\n",
            ),
            (
                "lib/mail/part.rb",
                "class Mail\n  class Part; def x; end; end\nend\n",
            ),
            (
                "lib/user.rb",
                "class User\n  def x = Mail.new(String.new)\nend\n",
            ),
            // What's added to Ruby's own classes isn't what they are.
            ("lib/string.rb", "class String\n  def shout; end\nend\n"),
        ]);
        assert_eq!(
            found,
            [
                "lib/extend/mail.rb > lib/mail.rb",
                "lib/user.rb > lib/mail.rb",
            ]
        );
    }

    #[test]
    fn the_nearest_of_two_classes_wins() {
        let config = "class Config\n  def x; end\nend\n";
        let found = edges(&[
            ("one/config.rb", config),
            ("one/main.rb", "Config.new\n"),
            ("two/config.rb", config),
            ("two/main.rb", "Config.new\n"),
            ("three/main.rb", "Config.new\n"),
        ]);
        assert_eq!(
            found,
            ["one/main.rb > one/config.rb", "two/main.rb > two/config.rb"]
        );
    }

    #[test]
    fn requires_name_files() {
        let found = edges(&[
            (
                "gems/a/lib/a.rb",
                "require 'a/util'\nrequire 'set'\nautoload :X, 'a/x'\nrequire \"a/#{name}\"\n",
            ),
            ("gems/a/lib/a/util.rb", ""),
            (
                "gems/a/lib/a/x.rb",
                "require_relative '../a'\nrequire_relative '../../../../../up'\nrequire 'net/http'\n",
            ),
            ("gems/a/lib/a/set.rb", ""),
            ("gems/a/lib/a/net/http.rb", ""),
            ("gems/b/lib/a/util.rb", ""),
            (
                "gems/a/spec/a_spec.rb",
                "require 'spec_helper'\nrequire('a')\n",
            ),
            ("gems/a/spec/spec_helper.rb", ""),
            ("tool/run.rb", "require 'cmd/go'\nrequire 'json'\n"),
            ("tool/cmd/go.rb", ""),
            ("tool/json.rb", ""),
        ]);
        assert_eq!(
            found,
            [
                "gems/a/lib/a.rb > gems/a/lib/a/util.rb",
                "gems/a/lib/a.rb > gems/a/lib/a/x.rb",
                "gems/a/lib/a/x.rb > gems/a/lib/a.rb",
                "gems/a/spec/a_spec.rb > gems/a/lib/a.rb",
                "gems/a/spec/a_spec.rb > gems/a/spec/spec_helper.rb",
                "tool/run.rb > tool/cmd/go.rb",
            ]
        );
    }

    #[test]
    fn odd_input_is_fine() {
        for text in [
            "",
            "class A < A\n X\nend",
            "class A < B\nend\nclass B < A\n def x = Y\nend",
            "module A\n class A::B::C\n  D = 1\n end\nend",
            "class É::Ü < É; É = 1; end",
        ] {
            edges(&[("a.rb", text), ("b.rb", text), ("c.rb", "A::Q; B::Y; É")]);
        }
    }
}
