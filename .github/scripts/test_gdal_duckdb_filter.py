import importlib.util
import pathlib
import tempfile
import unittest

SCRIPT = pathlib.Path(__file__).resolve().parent / "gdal-duckdb-filter.py"
SPEC = importlib.util.spec_from_file_location("gdal_duckdb_filter", SCRIPT)
assert SPEC and SPEC.loader
MOD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MOD)


class GdalDuckdbFilterTest(unittest.TestCase):
    def test_finds_renamed_caller_without_gdal_in_name(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            test_file = root / "crates" / "engine" / "src" / "tests.rs"
            test_file.parent.mkdir(parents=True)
            test_file.write_text(
                """
#[test]
fn legacy_vector_formats_open() {
    if !rustgis_data::source::gdal::test_runs().unwrap() {
        return;
    }
}

pub fn test_runs() -> Result<bool, String> {
    external::test_runs("A", "B", true)
}
""",
                encoding="utf-8",
            )
            found = MOD.find_test_runs_functions([root / "crates" / "engine"])
            self.assertEqual(found, ["legacy_vector_formats_open"])
            expr = MOD.build_filter([root / "crates" / "engine"])
            self.assertIn("legacy_vector_formats_open", expr)
            self.assertNotIn("::test_runs$", expr)

    def test_rejects_helper_calling_test_runs(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            test_file = root / "crates" / "engine" / "src" / "tests.rs"
            test_file.parent.mkdir(parents=True)
            test_file.write_text(
                """
fn require_gdal() -> bool {
    rustgis_data::source::gdal::test_runs().unwrap()
}

#[test]
fn hidden_caller() {
    if !require_gdal() {
        return;
    }
}
""",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(RuntimeError, "require_gdal"):
                MOD.find_test_runs_functions([root / "crates" / "engine"])

    def test_repo_callers_are_found(self) -> None:
        repo = SCRIPT.parents[2]
        found = MOD.find_test_runs_functions(
            [repo / "crates" / "data", repo / "crates" / "engine"]
        )
        # Spot-check callers that do not have gdal/duckdb in their test name.
        for expected in [
            "a_file_inside_a_geodatabase_adds_the_geodatabase",
            "postgres_databases",
            "jpeg2000_from_a_web_address",
            "sql_workspace_rows_and_schema",
        ]:
            self.assertIn(expected, found)


if __name__ == "__main__":
    unittest.main()
