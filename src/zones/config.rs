//! %AppData%\Barabashka\zones.json: layouts and which monitor uses which. On first run it is taken
//! over from PowerToys FancyZones, so the zones are the ones already in use.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::layout::Grid;
use crate::paths;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Config {
    pub monitors: Vec<MonitorLayout>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct MonitorLayout {
    /// Hardware name such as "IPS0001" and the connection it is on.
    pub monitor: String,
    pub instance: String,
    pub layout: Grid,
}

impl Config {
    pub fn set(&mut self, monitor: &str, instance: &str, layout: Grid) {
        match self.monitors.iter_mut().find(|m| m.monitor == monitor && m.instance == instance) {
            Some(entry) => entry.layout = layout,
            None => self.monitors.push(MonitorLayout {
                monitor: monitor.to_owned(),
                instance: instance.to_owned(),
                layout,
            }),
        }
    }

    /// The layout of this exact monitor, else of the same model, else three equal parts.
    pub fn layout_for(&self, monitor: &str, instance: &str, vertical: bool) -> Grid {
        self.monitors
            .iter()
            .find(|m| m.monitor == monitor && m.instance == instance)
            .or_else(|| self.monitors.iter().find(|m| m.monitor == monitor))
            .map_or_else(|| Grid::even("3", 3, vertical), |m| m.layout.clone())
    }
}

pub fn save(config: &Config) -> std::io::Result<()> {
    let Some(path) = paths::data("zones.json") else { return Ok(()) };
    if paths::unreadable::<Config>(&path) {
        return Err(std::io::Error::other("zones.json повреждён, поэтому не перезаписан"));
    }
    paths::write_atomic(&path, &serde_json::to_vec_pretty(config)?)
}

pub fn load() -> Config {
    let Some(path) = paths::data("zones.json") else { return Config::default() };
    if let Ok(bytes) = std::fs::read(&path) {
        // A file that is there but broken is left alone for the user to repair.
        return serde_json::from_slice(&bytes).unwrap_or_default();
    }

    let config = std::env::var_os("LOCALAPPDATA")
        .and_then(|d| import_fancy_zones(&PathBuf::from(d).join(r"Microsoft\PowerToys\FancyZones")))
        .unwrap_or_default();
    if !config.monitors.is_empty() {
        let _ = save(&config);
    }
    config
}

fn import_fancy_zones(dir: &Path) -> Option<Config> {
    let applied = std::fs::read_to_string(dir.join("applied-layouts.json")).ok()?;
    let custom = std::fs::read_to_string(dir.join("custom-layouts.json")).unwrap_or_default();
    Some(convert(&applied, &custom))
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct AppliedFile {
    applied_layouts: Vec<Applied>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Applied {
    device: Device,
    applied_layout: AppliedLayout,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Device {
    monitor: String,
    #[serde(default)]
    monitor_instance: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct AppliedLayout {
    uuid: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    show_spacing: bool,
    #[serde(default)]
    spacing: i32,
    #[serde(default)]
    zone_count: usize,
    #[serde(default)]
    sensitivity_radius: i32,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
struct CustomFile {
    custom_layouts: Vec<Custom>,
}

#[derive(Deserialize)]
struct Custom {
    uuid: String,
    name: String,
    #[serde(rename = "type")]
    kind: String,
    info: serde_json::Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct GridInfo {
    rows_percentage: Vec<u32>,
    columns_percentage: Vec<u32>,
    cell_child_map: Vec<Vec<usize>>,
}

fn convert(applied: &str, custom: &str) -> Config {
    // PowerToys may write a byte order mark.
    let clean = |s: &str| s.trim_start_matches('\u{feff}').to_owned();
    let Ok(applied) = serde_json::from_str::<AppliedFile>(&clean(applied)) else { return Config::default() };
    let custom: CustomFile = serde_json::from_str(&clean(custom)).unwrap_or_default();

    let mut config = Config::default();
    for entry in applied.applied_layouts {
        let wanted = &entry.applied_layout;
        let grid = match wanted.kind.as_str() {
            "custom" => custom
                .custom_layouts
                .iter()
                .find(|c| c.uuid.eq_ignore_ascii_case(&wanted.uuid) && c.kind == "grid")
                .and_then(|c| {
                    let info: GridInfo = serde_json::from_value(c.info.clone()).ok()?;
                    Some(Grid {
                        name: c.name.clone(),
                        rows: info.rows_percentage,
                        columns: info.columns_percentage,
                        cells: info.cell_child_map,
                        spacing: 0,
                        radius: 0,
                    })
                }),
            "rows" => Some(Grid::even("rows", wanted.zone_count, true)),
            "columns" => Some(Grid::even("columns", wanted.zone_count, false)),
            // The wide middle column of FancyZones' three-zone priority grid.
            "priority-grid" if wanted.zone_count == 3 => Some(Grid {
                columns: vec![2500, 5000, 2500],
                ..Grid::even("priority-grid", 3, false)
            }),
            "priority-grid" | "grid" => Some(template_grid(wanted.zone_count)),
            _ => None, // free-form "canvas" layouts and "blank" are not supported
        };
        let Some(mut grid) = grid else { continue };
        grid.spacing = if wanted.show_spacing { wanted.spacing } else { 0 };
        grid.radius = wanted.sensitivity_radius;

        let monitor = MonitorLayout {
            monitor: entry.device.monitor,
            instance: entry.device.monitor_instance,
            layout: grid,
        };
        // One entry per monitor (FancyZones keeps one per virtual desktop).
        if !config.monitors.iter().any(|m| m.monitor == monitor.monitor && m.instance == monitor.instance) {
            config.monitors.push(monitor);
        }
    }
    config
}

/// FancyZones' "grid" template: as square as it gets, the last zone taking the spare cells.
fn template_grid(count: usize) -> Grid {
    let count = count.clamp(1, 16);
    let mut rows = 1;
    while count / rows >= rows {
        rows += 1;
    }
    rows -= 1;
    let columns = count.div_ceil(rows);
    let mut cells = vec![vec![0; columns]; rows];
    let mut index = 0;
    for column in 0..columns {
        for row in &mut cells {
            row[column] = index.min(count - 1);
            index += 1;
        }
    }
    Grid {
        rows: Grid::even("", rows, true).rows,
        columns: Grid::even("", columns, false).columns,
        cells,
        ..Grid::even("grid", 1, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const APPLIED: &str = r#"{"applied-layouts":[
        {"device":{"monitor":"IPS0001","monitor-instance":"a","monitor-number":1},
         "applied-layout":{"uuid":"{AA}","type":"custom","show-spacing":true,"spacing":0,"zone-count":3,"sensitivity-radius":10}},
        {"device":{"monitor":"HPN3577","monitor-instance":"b"},
         "applied-layout":{"uuid":"{BB}","type":"custom","show-spacing":false,"spacing":6,"zone-count":3,"sensitivity-radius":10}}]}"#;

    const CUSTOM: &str = "\u{feff}{\"custom-layouts\":[
        {\"uuid\":\"{AA}\",\"name\":\"Google\",\"type\":\"grid\",\"info\":{\"rows\":1,\"columns\":2,
         \"rows-percentage\":[10000],\"columns-percentage\":[5000,5000],\"cell-child-map\":[[0,1]]}},
        {\"uuid\":\"{BB}\",\"name\":\"Rows\",\"type\":\"grid\",\"info\":{\"rows-percentage\":[3000,7000],
         \"columns-percentage\":[10000],\"cell-child-map\":[[0],[1]]}}]}";

    #[test]
    fn takes_over_the_layouts_in_use() {
        let config = convert(APPLIED, CUSTOM);
        assert_eq!(config.monitors.len(), 2);
        assert_eq!(config.layout_for("IPS0001", "a", false).name, "Google");
        let rows = config.layout_for("HPN3577", "other port", true);
        assert_eq!((rows.name.as_str(), rows.spacing, rows.radius), ("Rows", 0, 10));
    }

    #[test]
    fn the_grid_template_is_a_grid() {
        assert_eq!(template_grid(4).cells, [[0, 2], [1, 3]]);
        assert_eq!(template_grid(5).cells, [[0, 2, 4], [1, 3, 4]]);
        assert_eq!(template_grid(1).cells, [[0]]);
    }

    #[test]
    fn an_unknown_monitor_gets_three_parts() {
        let grid = Config::default().layout_for("XYZ", "", true);
        assert_eq!((grid.rows.len(), grid.columns.len()), (3, 1));
    }
}
