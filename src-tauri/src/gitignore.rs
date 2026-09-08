//! The .gitignore templates the New Repository form offers.
//!
//! The same collection GitHub Desktop lists, taken verbatim from the
//! `github/gitignore` collection it reads at `static/gitignore/*.gitignore`.
//! Names are the file names without the extension, exactly as GitHub Desktop
//! derives them, so "Node" here is the "Node" you would pick there.
//!
//! See `gitignore/README.md` for the revision, the licence (CC0 1.0), and how
//! to refresh the set. The files are embedded at build time rather than read
//! from disk: a packaged desktop app has no `static/` directory to read from,
//! and a template that goes missing should fail the build, not the user.

/// (name, file content) for every template, in the order the form lists them.
pub const TEMPLATES: &[(&str, &str)] = &[
    ("AL", include_str!("../gitignore/AL.gitignore")),
    (
        "Actionscript",
        include_str!("../gitignore/Actionscript.gitignore"),
    ),
    ("Ada", include_str!("../gitignore/Ada.gitignore")),
    (
        "AdventureGameStudio",
        include_str!("../gitignore/AdventureGameStudio.gitignore"),
    ),
    ("Agda", include_str!("../gitignore/Agda.gitignore")),
    ("Android", include_str!("../gitignore/Android.gitignore")),
    ("Angular", include_str!("../gitignore/Angular.gitignore")),
    (
        "AppEngine",
        include_str!("../gitignore/AppEngine.gitignore"),
    ),
    (
        "AppceleratorTitanium",
        include_str!("../gitignore/AppceleratorTitanium.gitignore"),
    ),
    (
        "ArchLinuxPackages",
        include_str!("../gitignore/ArchLinuxPackages.gitignore"),
    ),
    (
        "Autotools",
        include_str!("../gitignore/Autotools.gitignore"),
    ),
    (
        "Ballerina",
        include_str!("../gitignore/Ballerina.gitignore"),
    ),
    ("C++", include_str!("../gitignore/C++.gitignore")),
    ("C", include_str!("../gitignore/C.gitignore")),
    ("CFWheels", include_str!("../gitignore/CFWheels.gitignore")),
    ("CMake", include_str!("../gitignore/CMake.gitignore")),
    ("CUDA", include_str!("../gitignore/CUDA.gitignore")),
    ("CakePHP", include_str!("../gitignore/CakePHP.gitignore")),
    (
        "ChefCookbook",
        include_str!("../gitignore/ChefCookbook.gitignore"),
    ),
    ("Clojure", include_str!("../gitignore/Clojure.gitignore")),
    (
        "CodeIgniter",
        include_str!("../gitignore/CodeIgniter.gitignore"),
    ),
    (
        "CommonLisp",
        include_str!("../gitignore/CommonLisp.gitignore"),
    ),
    ("Composer", include_str!("../gitignore/Composer.gitignore")),
    (
        "Concrete5",
        include_str!("../gitignore/Concrete5.gitignore"),
    ),
    ("Coq", include_str!("../gitignore/Coq.gitignore")),
    ("CraftCMS", include_str!("../gitignore/CraftCMS.gitignore")),
    ("D", include_str!("../gitignore/D.gitignore")),
    ("DM", include_str!("../gitignore/DM.gitignore")),
    ("Dart", include_str!("../gitignore/Dart.gitignore")),
    ("Delphi", include_str!("../gitignore/Delphi.gitignore")),
    ("Deno", include_str!("../gitignore/Deno.gitignore")),
    ("Dotnet", include_str!("../gitignore/Dotnet.gitignore")),
    ("Drupal", include_str!("../gitignore/Drupal.gitignore")),
    (
        "EPiServer",
        include_str!("../gitignore/EPiServer.gitignore"),
    ),
    ("Eagle", include_str!("../gitignore/Eagle.gitignore")),
    ("Elisp", include_str!("../gitignore/Elisp.gitignore")),
    ("Elixir", include_str!("../gitignore/Elixir.gitignore")),
    ("Elm", include_str!("../gitignore/Elm.gitignore")),
    ("Erlang", include_str!("../gitignore/Erlang.gitignore")),
    (
        "ExpressionEngine",
        include_str!("../gitignore/ExpressionEngine.gitignore"),
    ),
    ("ExtJs", include_str!("../gitignore/ExtJs.gitignore")),
    ("Fancy", include_str!("../gitignore/Fancy.gitignore")),
    ("Finale", include_str!("../gitignore/Finale.gitignore")),
    ("Firebase", include_str!("../gitignore/Firebase.gitignore")),
    (
        "FlaxEngine",
        include_str!("../gitignore/FlaxEngine.gitignore"),
    ),
    ("Flutter", include_str!("../gitignore/Flutter.gitignore")),
    (
        "ForceDotCom",
        include_str!("../gitignore/ForceDotCom.gitignore"),
    ),
    ("Fortran", include_str!("../gitignore/Fortran.gitignore")),
    ("FuelPHP", include_str!("../gitignore/FuelPHP.gitignore")),
    ("GWT", include_str!("../gitignore/GWT.gitignore")),
    ("Gcov", include_str!("../gitignore/Gcov.gitignore")),
    ("GitBook", include_str!("../gitignore/GitBook.gitignore")),
    (
        "GitHubPages",
        include_str!("../gitignore/GitHubPages.gitignore"),
    ),
    ("Gleam", include_str!("../gitignore/Gleam.gitignore")),
    ("Go", include_str!("../gitignore/Go.gitignore")),
    ("Godot", include_str!("../gitignore/Godot.gitignore")),
    ("Gradle", include_str!("../gitignore/Gradle.gitignore")),
    ("Grails", include_str!("../gitignore/Grails.gitignore")),
    ("HIP", include_str!("../gitignore/HIP.gitignore")),
    ("Haskell", include_str!("../gitignore/Haskell.gitignore")),
    ("Haxe", include_str!("../gitignore/Haxe.gitignore")),
    ("IAR", include_str!("../gitignore/IAR.gitignore")),
    ("IGORPro", include_str!("../gitignore/IGORPro.gitignore")),
    ("Idris", include_str!("../gitignore/Idris.gitignore")),
    ("JBoss", include_str!("../gitignore/JBoss.gitignore")),
    (
        "JENKINS_HOME",
        include_str!("../gitignore/JENKINS_HOME.gitignore"),
    ),
    ("Java", include_str!("../gitignore/Java.gitignore")),
    ("Jekyll", include_str!("../gitignore/Jekyll.gitignore")),
    ("Joomla", include_str!("../gitignore/Joomla.gitignore")),
    ("Julia", include_str!("../gitignore/Julia.gitignore")),
    ("Katalon", include_str!("../gitignore/Katalon.gitignore")),
    ("KiCad", include_str!("../gitignore/KiCad.gitignore")),
    ("Kohana", include_str!("../gitignore/Kohana.gitignore")),
    ("Kotlin", include_str!("../gitignore/Kotlin.gitignore")),
    ("LabVIEW", include_str!("../gitignore/LabVIEW.gitignore")),
    (
        "LangChain",
        include_str!("../gitignore/LangChain.gitignore"),
    ),
    ("Laravel", include_str!("../gitignore/Laravel.gitignore")),
    ("Lasal", include_str!("../gitignore/Lasal.gitignore")),
    ("Lean", include_str!("../gitignore/Lean.gitignore")),
    (
        "Leiningen",
        include_str!("../gitignore/Leiningen.gitignore"),
    ),
    (
        "LemonStand",
        include_str!("../gitignore/LemonStand.gitignore"),
    ),
    ("Lilypond", include_str!("../gitignore/Lilypond.gitignore")),
    ("Lithium", include_str!("../gitignore/Lithium.gitignore")),
    ("Lua", include_str!("../gitignore/Lua.gitignore")),
    ("Luau", include_str!("../gitignore/Luau.gitignore")),
    ("Magento", include_str!("../gitignore/Magento.gitignore")),
    ("Maven", include_str!("../gitignore/Maven.gitignore")),
    ("Mercury", include_str!("../gitignore/Mercury.gitignore")),
    (
        "MetaProgrammingSystem",
        include_str!("../gitignore/MetaProgrammingSystem.gitignore"),
    ),
    ("ModelSim", include_str!("../gitignore/ModelSim.gitignore")),
    ("Modelica", include_str!("../gitignore/Modelica.gitignore")),
    ("MoonBit", include_str!("../gitignore/MoonBit.gitignore")),
    ("Nanoc", include_str!("../gitignore/Nanoc.gitignore")),
    ("Nestjs", include_str!("../gitignore/Nestjs.gitignore")),
    ("Nextjs", include_str!("../gitignore/Nextjs.gitignore")),
    ("Nim", include_str!("../gitignore/Nim.gitignore")),
    ("Nix", include_str!("../gitignore/Nix.gitignore")),
    ("Node", include_str!("../gitignore/Node.gitignore")),
    ("OCaml", include_str!("../gitignore/OCaml.gitignore")),
    (
        "Objective-C",
        include_str!("../gitignore/Objective-C.gitignore"),
    ),
    ("Opa", include_str!("../gitignore/Opa.gitignore")),
    ("OpenCart", include_str!("../gitignore/OpenCart.gitignore")),
    (
        "OracleForms",
        include_str!("../gitignore/OracleForms.gitignore"),
    ),
    ("Packer", include_str!("../gitignore/Packer.gitignore")),
    ("Perl", include_str!("../gitignore/Perl.gitignore")),
    ("Phalcon", include_str!("../gitignore/Phalcon.gitignore")),
    (
        "PlayFramework",
        include_str!("../gitignore/PlayFramework.gitignore"),
    ),
    ("Plone", include_str!("../gitignore/Plone.gitignore")),
    (
        "Prestashop",
        include_str!("../gitignore/Prestashop.gitignore"),
    ),
    (
        "Processing",
        include_str!("../gitignore/Processing.gitignore"),
    ),
    (
        "PureScript",
        include_str!("../gitignore/PureScript.gitignore"),
    ),
    ("Python", include_str!("../gitignore/Python.gitignore")),
    ("Qooxdoo", include_str!("../gitignore/Qooxdoo.gitignore")),
    ("Qt", include_str!("../gitignore/Qt.gitignore")),
    ("R", include_str!("../gitignore/R.gitignore")),
    ("ROS", include_str!("../gitignore/ROS.gitignore")),
    ("Racket", include_str!("../gitignore/Racket.gitignore")),
    ("Rails", include_str!("../gitignore/Rails.gitignore")),
    ("Raku", include_str!("../gitignore/Raku.gitignore")),
    ("ReScript", include_str!("../gitignore/ReScript.gitignore")),
    (
        "RhodesRhomobile",
        include_str!("../gitignore/RhodesRhomobile.gitignore"),
    ),
    ("Ruby", include_str!("../gitignore/Ruby.gitignore")),
    ("Rust", include_str!("../gitignore/Rust.gitignore")),
    ("SCons", include_str!("../gitignore/SCons.gitignore")),
    (
        "SSDT-sqlproj",
        include_str!("../gitignore/SSDT-sqlproj.gitignore"),
    ),
    (
        "Salesforce",
        include_str!("../gitignore/Salesforce.gitignore"),
    ),
    ("Sass", include_str!("../gitignore/Sass.gitignore")),
    ("Scala", include_str!("../gitignore/Scala.gitignore")),
    ("Scheme", include_str!("../gitignore/Scheme.gitignore")),
    (
        "Scrivener",
        include_str!("../gitignore/Scrivener.gitignore"),
    ),
    ("Sdcc", include_str!("../gitignore/Sdcc.gitignore")),
    ("SeamGen", include_str!("../gitignore/SeamGen.gitignore")),
    ("SketchUp", include_str!("../gitignore/SketchUp.gitignore")),
    (
        "Smalltalk",
        include_str!("../gitignore/Smalltalk.gitignore"),
    ),
    (
        "SolidWorks",
        include_str!("../gitignore/SolidWorks.gitignore"),
    ),
    (
        "Solidity-Remix",
        include_str!("../gitignore/Solidity-Remix.gitignore"),
    ),
    ("Stella", include_str!("../gitignore/Stella.gitignore")),
    ("SugarCRM", include_str!("../gitignore/SugarCRM.gitignore")),
    ("Swift", include_str!("../gitignore/Swift.gitignore")),
    ("Symfony", include_str!("../gitignore/Symfony.gitignore")),
    (
        "SymphonyCMS",
        include_str!("../gitignore/SymphonyCMS.gitignore"),
    ),
    ("TeX", include_str!("../gitignore/TeX.gitignore")),
    (
        "Terraform",
        include_str!("../gitignore/Terraform.gitignore"),
    ),
    (
        "TestComplete",
        include_str!("../gitignore/TestComplete.gitignore"),
    ),
    (
        "Textpattern",
        include_str!("../gitignore/Textpattern.gitignore"),
    ),
    (
        "TurboGears2",
        include_str!("../gitignore/TurboGears2.gitignore"),
    ),
    ("TwinCAT3", include_str!("../gitignore/TwinCAT3.gitignore")),
    ("Typo3", include_str!("../gitignore/Typo3.gitignore")),
    ("Unity", include_str!("../gitignore/Unity.gitignore")),
    (
        "UnrealEngine",
        include_str!("../gitignore/UnrealEngine.gitignore"),
    ),
    ("VBA", include_str!("../gitignore/VBA.gitignore")),
    ("VVVV", include_str!("../gitignore/VVVV.gitignore")),
    (
        "VisualStudio",
        include_str!("../gitignore/VisualStudio.gitignore"),
    ),
    ("Waf", include_str!("../gitignore/Waf.gitignore")),
    (
        "WordPress",
        include_str!("../gitignore/WordPress.gitignore"),
    ),
    ("Xojo", include_str!("../gitignore/Xojo.gitignore")),
    ("Yeoman", include_str!("../gitignore/Yeoman.gitignore")),
    ("Yii", include_str!("../gitignore/Yii.gitignore")),
    (
        "ZendFramework",
        include_str!("../gitignore/ZendFramework.gitignore"),
    ),
    ("Zephir", include_str!("../gitignore/Zephir.gitignore")),
    ("Zig", include_str!("../gitignore/Zig.gitignore")),
    ("bun", include_str!("../gitignore/bun.gitignore")),
    ("ecu.test", include_str!("../gitignore/ecu.test.gitignore")),
];

/// Template names for the form's dropdown.
pub fn names() -> Vec<&'static str> {
    TEMPLATES.iter().map(|(name, _)| *name).collect()
}

/// A template's file content, if the name is one we ship.
pub fn content(name: &str) -> Option<&'static str> {
    TEMPLATES
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, body)| *body)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `include_str!` is resolved at compile time from a hand-listed table, so a
    /// template added to the directory is invisible until it is listed here.
    #[test]
    fn every_template_file_is_listed() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("gitignore");
        let mut on_disk: Vec<String> = std::fs::read_dir(&dir)
            .expect("gitignore/ ships with the crate")
            .filter_map(Result::ok)
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                name.strip_suffix(".gitignore").map(str::to_string)
            })
            .collect();
        on_disk.sort();

        let mut listed: Vec<String> = names().into_iter().map(str::to_string).collect();
        listed.sort();
        assert_eq!(
            listed, on_disk,
            "src/gitignore.rs and gitignore/ disagree - see gitignore/README.md"
        );
    }

    /// The names are GitHub Desktop's: the file name, extension stripped.
    #[test]
    fn names_match_github_desktop() {
        // A spread of the collection, including the one name that is not
        // alphanumeric and the two that are not capitalised.
        for expected in ["Node", "Rust", "Python", "Go", "C++", "bun", "ecu.test"] {
            assert!(
                content(expected).is_some(),
                "{expected} is missing from the collection"
            );
        }
        // Nothing carries the extension into its name, or a directory prefix.
        for name in names() {
            assert!(!name.ends_with(".gitignore"), "{name} keeps its extension");
            assert!(!name.contains(['/', '\\']), "{name} is a path");
            assert!(!name.trim().is_empty());
        }
        assert_eq!(content("Nope"), None);
        assert_eq!(content(""), None);
    }

    /// Embedded content must be the file on disk, byte for byte: these are
    /// copied verbatim from upstream and written out unchanged, so any rewrite
    /// - a stray end-of-line normalisation especially - is a defect.
    #[test]
    fn embedded_content_matches_the_file_on_disk() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("gitignore");
        for (name, body) in TEMPLATES {
            let path = dir.join(format!("{name}.gitignore"));
            let on_disk = std::fs::read_to_string(&path).expect(name);
            assert_eq!(*body, on_disk, "{name} differs from {}", path.display());
        }
        // One upstream template really is CRLF; `.gitattributes` marks the
        // directory `-text` so git never rewrites it on any platform.
        assert!(
            content("Lasal").unwrap().contains("\r\n"),
            "Lasal is CRLF upstream - something normalised it"
        );
    }

    /// Content is upstream's, not a summary of it - it is what gets written.
    #[test]
    fn content_is_the_real_template() {
        let node = content("Node").unwrap();
        assert!(node.contains("node_modules/"), "{node}");
        assert!(
            node.len() > 500,
            "Node's template is a long file, not a stub: {} bytes",
            node.len()
        );
        // Upstream's Rust template ignores `target`, not `target/` as the
        // hand-written one this replaced did - a small sign the content really
        // is the collection's and not a paraphrase of it.
        let rust = content("Rust").unwrap();
        assert!(rust.contains("\ntarget\n"), "{rust}");
        assert!(rust.contains("**/*.rs.bk"), "{rust}");
        // Every template has something in it.
        for (name, body) in TEMPLATES {
            assert!(!body.trim().is_empty(), "{name} is empty");
        }
    }
}
