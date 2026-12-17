import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import ExcelJS from "exceljs";
import { readSheetMatrix } from "../src/lib/xlsx.ts";

// Round trip through the real exceljs reader: it guards the dependency
// overrides in the root package.json (unzipper, uuid, glob, brace-expansion),
// which replace transitive dependencies of exceljs.
test("readSheetMatrix: numbers, rich text, blank rows and absent cells", async () => {
  const dir = await mkdtemp(join(tmpdir(), "foundry-xlsx-"));
  try {
    const file = join(dir, "sheet.xlsx");
    const workbook = new ExcelJS.Workbook();
    const sheet = workbook.addWorksheet("A5");
    sheet.getCell("B1").value = "A5 : Population";
    sheet.getCell("B3").value = {
      richText: [{ text: "ශ්‍රී ලංකා " }, { text: "Sri Lanka" }],
    };
    sheet.getCell("C3").value = 21_763_170;
    sheet.getCell("D3").value = { formula: "C3*2", result: 43_526_340 };
    await workbook.xlsx.writeFile(file);

    const matrix = await readSheetMatrix(file);
    assert.equal(matrix.length, 3);
    assert.deepEqual(matrix[1], []);
    assert.equal(matrix[0]?.[1], "A5 : Population");
    assert.equal(matrix[0]?.[0], undefined);
    assert.equal(matrix[2]?.[1], "ශ්‍රී ලංකා Sri Lanka");
    assert.equal(matrix[2]?.[2], 21_763_170);
    assert.equal(matrix[2]?.[3], 43_526_340);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
