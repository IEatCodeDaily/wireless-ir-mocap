# Paper: FTM-synced low-cost active-IR tracking → IEEE Sensors Letters

Target: **IEEE Sensors Letters** (Scimago Q2, no page charges, 4-page hard limit incl. references).
Class: `IEEE_lsens.cls` V1.0 (official, Michael Shell; taken from an arXiv source bundle since the IEEE zip is Overleaf-only).

Build: `python make_figures.py` (also writes `figures/table_records.tex`, the per-record Table 1 rows) (asserts headline numbers against raw analyzer CSV; fonts embedded TrueType, no Type 3) then `tectonic -X compile main.tex`.
Data source: the public dataset repo, cloned at `E:/Projects/ftm-camera-timesync-dataset` (make_figures.py also runs from its `paper/` folder).
`refs.bib` entries were all fetched from DOIs via CrossRef. None were written by hand.

## Before submission (ScholarOne, Regular Letter)

- [x] Corresponding e-mail: 23823004@mahasiswa.itb.ac.id
- [x] Supervisor co-author: Eko Mursito Budi (ITB, KK Fisika Teknik). Published contact: mursito@itb.ac.id (his IEEE paper). Tell him before submitting; ScholarOne e-mails every co-author.
- [x] ORCID for every author (compulsory; entered in ScholarOne, not the PDF). Raisal: 0009-0009-5285-1353 (confirmed); Eko M. Budi: 0000-0002-4859-7294 (linked from his scholar.itb.ac.id profile)
- [x] Data public: github.com/IEatCodeDaily/ftm-camera-timesync-dataset (CC BY 4.0 data / MIT code; clean-clone reproduction of make_figures.py verified). Optional: Zenodo DOI = log in to zenodo.org with GitHub, toggle the repo on, create a GitHub release.
- [x] EDICS: **APPL** (sensor applications; matches the letter's subject line). Second choice NET (sensor system networks / telemetry). Keywords = the paper's Index Terms.
- [x] Graphical abstract: `figures/graphical_abstract.png` (1200x600, from `make_graphical_abstract.py`). The IEEE SL page lists a 'Graphical Abstract Template' heading with no file link, so it was built to match the paper's figures.
- [ ] PDF eXpress: not used by Sensors Letters initial submission (ScholarOne builds its own proof). Fonts already all embedded (pdffonts: no Type 3).

Fallback if rejected: IEEE Access (Q1, USD 2,160 APC, no page limit), submitted as-is.
Expansion later: IEEE Sensors Journal (Q1, 8 pages free) once 3-D rigid-bar accuracy + optical exposure skew exist.
