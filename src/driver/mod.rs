use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Android,
    Ios,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub device_id: String,
    pub platform: Platform,
    pub name: String,
    pub state: String,
    pub os_version: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Rect {
    pub x1: i32,
    pub y1: i32,
    pub x2: i32,
    pub y2: i32,
}

impl Rect {
    pub fn center(&self) -> (i32, i32) {
        ((self.x1 + self.x2) / 2, (self.y1 + self.y2) / 2)
    }

    pub fn is_valid(&self, screen_w: i32, screen_h: i32) -> bool {
        self.x2 > self.x1
            && self.y2 > self.y1
            && self.x2 > 0
            && self.y2 > 0
            && self.x1 < screen_w
            && self.y1 < screen_h
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RawUiNode {
    pub class_name: String,
    pub resource_id: Option<String>,
    pub text: Option<String>,
    pub content_desc: Option<String>,
    pub clickable: bool,
    pub enabled: bool,
    pub focused: bool,
    pub checked: Option<bool>,
    pub visible: bool,
    pub bounds: Rect,
    pub children: Vec<RawUiNode>,
}

#[cfg(test)]
mod tests {
    use super::Rect;

    #[test]
    fn rect_center_averages_coordinates() {
        let r = Rect {
            x1: 10,
            y1: 20,
            x2: 30,
            y2: 50,
        };
        assert_eq!(r.center(), (20, 35));
    }

    #[test]
    fn rect_is_valid_requires_positive_area_and_screen_overlap() {
        assert!(Rect {
            x1: 0,
            y1: 0,
            x2: 1080,
            y2: 1920,
        }
        .is_valid(1080, 1920));
        assert!(
            !Rect {
                x1: 10,
                y1: 10,
                x2: 10,
                y2: 20,
            }
            .is_valid(1080, 1920),
            "zero width must be invalid"
        );
        assert!(
            !Rect {
                x1: 2000,
                y1: 0,
                x2: 3000,
                y2: 100,
            }
            .is_valid(1080, 1920),
            "fully right of screen must be invalid"
        );
        assert!(
            Rect {
                x1: -50,
                y1: 0,
                x2: 50,
                y2: 100,
            }
            .is_valid(1080, 1920),
            "negative x1 still overlapping the screen is valid"
        );
    }
}
