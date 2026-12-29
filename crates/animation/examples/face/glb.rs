//! Append to a self-contained GLB. The old views, in particular the images, binds and
//! animation keys, keep their bytes and their indices.
use agentengine_core::{Fault, Result, Vec3};
use serde_json::{Value, json};

pub struct File {
    pub root: Value,
    data: Vec<u8>,
    views: Vec<Value>,
    pub accessors: Vec<Value>,
}

pub fn broken() -> Fault {
    Fault::new("expected a GLB with one embedded buffer").fix("export a binary glTF 2.0 file with its pictures inside")
}

pub fn list<'a>(object: &'a mut Value, key: &str) -> Result<&'a mut Vec<Value>> {
    let map = object.as_object_mut().ok_or_else(broken)?;
    map.entry(key).or_insert_with(|| json!([])).as_array_mut().ok_or_else(broken)
}

impl File {
    pub fn read(bytes: &[u8]) -> Result<Self> {
        let number = |i: usize| bytes.get(i..)?.first_chunk::<4>().copied().map(u32::from_le_bytes).map(|n| n as usize);
        let end = 20 + number(12).ok_or_else(broken)?;
        if !bytes.starts_with(b"glTF")
            || number(4) != Some(2)
            || number(8) != Some(bytes.len())
            || bytes.get(16..20) != Some(b"JSON")
            || bytes.get(end + 4..end + 8) != Some(b"BIN\0")
            || number(end) != Some(bytes.len().saturating_sub(end + 8))
        {
            return Err(broken());
        }
        let mut root: Value = serde_json::from_slice(&bytes[20..end])
            .map_err(|e| Fault::new(e.to_string()).fix("export the GLB again"))?;
        if list(&mut root, "buffers")?.len() != 1
            || !root["buffers"][0].is_object()
            || !root["buffers"][0]["uri"].is_null()
            || root["images"].as_array().is_some_and(|images| {
                images.iter().any(|image| image["uri"].as_str().is_some_and(|s| !s.starts_with("data:")))
            })
        {
            return Err(broken());
        }
        let views = std::mem::take(list(&mut root, "bufferViews")?);
        let accessors = std::mem::take(list(&mut root, "accessors")?);
        Ok(Self { root, data: bytes[end + 8..].to_vec(), views, accessors })
    }

    pub fn finish(mut self) -> Result<Vec<u8>> {
        self.data.resize(self.data.len().next_multiple_of(4), 0);
        self.root["buffers"][0]["byteLength"] = self.data.len().into();
        self.root["bufferViews"] = self.views.into();
        self.root["accessors"] = self.accessors.into();
        let mut text = self.root.to_string().into_bytes();
        text.resize(text.len().next_multiple_of(4), b' ');
        let size = u32::try_from(28 + text.len() + self.data.len())
            .map_err(|_| Fault::new("the new GLB is over 4 GiB").fix("reduce the model with tidy first"))?;
        let head = [2u32, size, text.len() as u32].map(u32::to_le_bytes);
        Ok([
            b"glTF",
            head.as_flattened(),
            b"JSON",
            &text,
            &(self.data.len() as u32).to_le_bytes(),
            b"BIN\0",
            &self.data,
        ]
        .concat())
    }

    pub fn view(&mut self, bytes: impl IntoIterator<Item = u8>) -> usize {
        self.data.resize(self.data.len().next_multiple_of(4), 0);
        let start = self.data.len();
        self.data.extend(bytes);
        self.views.push(json!({"buffer":0,"byteOffset":start,"byteLength":self.data.len()-start}));
        self.views.len() - 1
    }

    /// Most vertices do not move at all. A sparse glTF accessor leaves them out of the file.
    pub fn vectors(&mut self, points: &[Vec3], delta: bool) -> usize {
        let mut low = Vec3::INF;
        let mut high = -low;
        let mut moved = Vec::new();
        for (i, p) in points.iter().enumerate() {
            low = low.min(*p);
            high = high.max(*p);
            if delta && *p != Vec3::ZERO {
                moved.push(i as u32);
            }
        }
        let mut accessor =
            json!({"count":points.len(),"componentType":5126,"type":"VEC3","min":low.to_array(),"max":high.to_array()});
        if delta && moved.len() * 2 < points.len() {
            if !moved.is_empty() {
                let indices = self.view(moved.iter().flat_map(|i| i.to_le_bytes()));
                let values =
                    self.view(moved.iter().flat_map(|&i| points[i as usize].to_array()).flat_map(f32::to_le_bytes));
                accessor["sparse"] = json!({"count":moved.len(),"indices":{"bufferView":indices,"componentType":5125},"values":{"bufferView":values}});
            }
        } else {
            accessor["bufferView"] =
                self.view(points.iter().flat_map(|v| v.to_array()).flat_map(f32::to_le_bytes)).into();
        }
        self.accessors.push(accessor);
        self.accessors.len() - 1
    }
}
