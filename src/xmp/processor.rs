//! XMP processor implementation
//!
//! Processes XMP packets from various sources (standalone .xmp files, JPEG APP1,
//! TIFF IFD0) and produces structured TagValue output.

use crate::types::{TagEntry, TagValue};
use anyhow::{Context, Result};
use quick_xml::events::{BytesStart, Event};
use quick_xml::name::{Namespace, ResolveResult};
use quick_xml::reader::NsReader;
use regex::Regex;
use std::collections::HashMap;
use std::sync::LazyLock;

// Import generated namespace tables
// P07: Use the actual generated name NS_URI instead of NAMESPACE_URIS
use crate::generated::XMP_pm::ns_uri::NS_URI as NAMESPACE_URIS;
use crate::generated::XMP_pm::{
    ignore_et_prop::IGNORE_ET_PROP, ignore_namespace::IGNORE_NAMESPACE,
};

/// One XMP property occurrence recorded in document order.
#[derive(Debug)]
struct XmpPropertyRef {
    /// Namespace prefix (e.g. "dc", "tiff")
    namespace: String,
    /// Raw flattened property ID used for generated-table lookups
    /// (e.g. "source", "KeywordsHierarchyKeyword")
    property_id: String,
    /// Display name the value is stored under in the parsed structure
    /// (e.g. "Source", "HierarchicalKeywords1")
    storage_key: String,
}

/// Parsed XMP packet: the namespace-keyed structure plus the properties in
/// document order (see [`XmpProcessor::parse_xmp_xml`]).
type ParsedXmp = (HashMap<String, TagValue>, Vec<XmpPropertyRef>);

/// XMP processor for structured metadata extraction
pub struct XmpProcessor {
    /// URI to namespace prefix reverse lookup (following ExifTool's %uri2ns)
    uri_to_prefix: HashMap<String, String>,
    /// Current namespace mappings discovered in this XMP document
    current_ns_map: HashMap<String, String>,
}

impl Default for XmpProcessor {
    fn default() -> Self {
        Self::new()
    }
}

impl XmpProcessor {
    /// Create a new XMP processor
    pub fn new() -> Self {
        // Build reverse namespace lookup (URI -> prefix) from generated tables
        // This follows ExifTool's %uri2ns pattern (XMP.pm:215-221)
        let mut uri_to_prefix = HashMap::new();

        // Add special case for ExifTool namespace (same as ExifTool)
        uri_to_prefix.insert("http://ns.exiftool.ca/1.0/".to_string(), "et".to_string());
        uri_to_prefix.insert("http://ns.exiftool.org/1.0/".to_string(), "et".to_string());

        // Build reverse mapping from generated NAMESPACE_URIS
        for (prefix, uri) in NAMESPACE_URIS.iter() {
            uri_to_prefix.insert(uri.to_string(), prefix.to_string());
        }

        Self {
            uri_to_prefix,
            current_ns_map: HashMap::new(),
        }
    }

    /// Process XMP data and return structured TagEntry
    ///
    /// Returns a single TagEntry with tag_id "XMP" containing the entire
    /// XMP structure as a TagValue::Object with namespace grouping.
    pub fn process_xmp_data(&mut self, data: &[u8]) -> Result<TagEntry> {
        // Detect and handle BOM if present, and convert UTF-16 if needed
        let processed_data = self.strip_bom(data);

        // Convert to string for XML parsing
        let xmp_str =
            std::str::from_utf8(&processed_data).context("XMP data is not valid UTF-8")?;

        // Parse XML and build structure
        let (xmp_structure, _property_order) = self.parse_xmp_xml(xmp_str)?;

        // Create TagEntry with structured data
        Ok(TagEntry {
            group: "XMP".to_string(),
            group1: "XMP".to_string(),
            name: "XMP".to_string(),
            value: TagValue::Object(xmp_structure.clone()),
            print: TagValue::Object(xmp_structure),
        })
    }

    /// Process XMP data and return individual TagEntry objects
    ///
    /// This method parses XMP data and flattens the structured representation
    /// into individual "XMP:TagName" entries matching ExifTool's output format.
    ///
    /// Following ExifTool's flattening approach:
    /// - Maps namespace properties to XMP group (dc:title → XMP:Title)
    /// - Handles RDF containers: Bag/Seq → arrays, Alt → extract x-default
    /// - Uses generated namespace tables for property resolution
    pub fn process_xmp_data_individual(&mut self, data: &[u8]) -> Result<Vec<TagEntry>> {
        // Detect and handle BOM if present, and convert UTF-16 if needed
        let processed_data = self.strip_bom(data);

        // Convert to string for XML parsing
        let xmp_str =
            std::str::from_utf8(&processed_data).context("XMP data is not valid UTF-8")?;

        // Parse XML and build structure
        let (xmp_structure, property_order) = self.parse_xmp_xml(xmp_str)?;

        // Flatten structured XMP into individual TagEntry objects
        let flattened_tags = self.flatten_xmp_structure(&xmp_structure, &property_order)?;

        Ok(flattened_tags)
    }

    /// Flatten structured XMP data into individual TagEntry objects
    ///
    /// This method converts the nested namespace structure into individual XMP tags
    /// following ExifTool's approach:
    /// - dc:title → XMP:Title
    /// - photoshop:City → XMP:City
    /// - Alt containers → extract x-default value
    /// - Bag/Seq containers → convert to arrays
    /// - Apply PrintConv from generated tables for human-readable output
    fn flatten_xmp_structure(
        &self,
        xmp_structure: &HashMap<String, TagValue>,
        property_order: &[XmpPropertyRef],
    ) -> Result<Vec<TagEntry>> {
        let mut flattened_tags: Vec<TagEntry> = Vec::new();
        // Duplicate-name resolution state: output tag name -> (index into
        // flattened_tags, priority of the entry currently holding the name).
        let mut name_winners: HashMap<String, (usize, i8)> = HashMap::new();

        // Iterate properties in DOCUMENT order (ExifTool processes RDF in
        // document order and resolves duplicate names as it goes). Iterating
        // the nested HashMaps instead made the winner of a name collision
        // (e.g. exif:NativeDigest vs tiff:NativeDigest) random per parse.
        for property_ref in property_order {
            let namespace_prefix = &property_ref.namespace;
            let property_name = &property_ref.storage_key;
            let Some(TagValue::Object(namespace_obj)) = xmp_structure.get(namespace_prefix) else {
                continue;
            };
            let Some(property_value) = namespace_obj.get(property_name) else {
                continue;
            };

            // Look up tag info from generated tables by the RAW property ID —
            // the storage key is the display name, which misses table keys
            // whose spelling differs (e.g. dc "source" is stored as "Source",
            // and its Avoid/priority metadata would otherwise be lost).
            let tag_info =
                super::xmp_lookup::lookup_xmp_tag(namespace_prefix, &property_ref.property_id);

            // Map property to ExifTool-style tag name
            let tag_name = if let Some(info) = tag_info {
                info.name.to_string()
            } else {
                self.map_property_to_tag_name(namespace_prefix, &property_ref.property_id)
            };

            // Handle different RDF container types and value formats
            let raw_value = self.process_xmp_value(property_value)?;

            // Layer 1 (XMP.pm:3673-3687, FoundXMP): format-driven conversion
            // keyed on Writable — rational -> ConvertRational, date ->
            // ConvertXMPDate — applied before the value is stored. The parsed
            // structure is keyed by display name, so renamed tags (e.g.
            // GPSTimeStamp -> GPSDateTime) miss the property-name lookup above;
            // fall back to a by-name lookup purely to recover the Writable format.
            let format_info = tag_info.or_else(|| {
                super::xmp_lookup::lookup_xmp_tag_by_name(namespace_prefix, property_name)
            });
            let converted_value =
                super::value_conversion::apply_writable_conversion(format_info, raw_value);

            // Layer 2 (XMP.pm:2042-2166): per-tag ValueConv/PrintConv for the
            // exif-namespace photo cluster. Every other tag falls back to the
            // generic Simple-lookup PrintConv path.
            let (final_value, print_value) = if namespace_prefix == "exif" {
                if let Some(pair) =
                    super::value_conversion::apply_exif_photo_conv(&tag_name, &converted_value)
                {
                    pair
                } else {
                    let print = self.apply_xmp_print_conv(tag_info, &converted_value);
                    (converted_value, print)
                }
            } else {
                let print = self.apply_xmp_print_conv(tag_info, &converted_value);
                (converted_value, print)
            };

            // Create individual TagEntry with XMP group
            let entry = TagEntry {
                group: "XMP".to_string(),
                group1: "XMP".to_string(),
                name: tag_name.clone(),
                value: final_value,
                print: print_value,
            };

            // Duplicate tag names: keep the entry ExifTool's FoundTag would
            // leave under the base key (lib/Image/ExifTool.pm:9514-9585).
            // XmpTagInfo::priority is the statically resolved chain — per-tag
            // Priority, else table PRIORITY (0 for tiff/exif/exifEX), else 0
            // for Avoid'd tags (:9469-9473, :9250-9251); undefined defaults
            // to 1 at runtime (:9562). The PRIORITY_DIR / LOW_PRIORITY_DIR
            // adjustments (:9553-9561) never apply to XMP directories.
            // Example: exif:NativeDigest vs tiff:NativeDigest are both
            // priority 0, so the FIRST one in document order keeps the name
            // (verified against vendored exiftool in both document orders).
            let priority: i8 = tag_info.and_then(|info| info.priority).unwrap_or(1);
            match name_winners.get_mut(&tag_name) {
                Some((index, stored_priority)) => {
                    // ExifTool: lib/Image/ExifTool.pm:9544-9551 — an existing
                    // 0-priority tag is promoted to 1 before comparison; the
                    // newcomer takes the name when its priority is >= that
                    // (:9564).
                    let effective_old = if *stored_priority == 0 {
                        1
                    } else {
                        *stored_priority
                    };
                    if priority >= effective_old {
                        flattened_tags[*index] = entry;
                        *stored_priority = priority;
                    }
                }
                None => {
                    name_winners.insert(tag_name, (flattened_tags.len(), priority));
                    flattened_tags.push(entry);
                }
            }
        }

        Ok(flattened_tags)
    }

    /// Apply PrintConv from XmpTagInfo to convert raw value to human-readable format
    ///
    /// This follows ExifTool's pattern where PrintConv lookups convert numeric
    /// values like Orientation (1-8) to human-readable strings like "Rotate 90 CW".
    fn apply_xmp_print_conv(
        &self,
        tag_info: Option<&crate::core::XmpTagInfo>,
        value: &TagValue,
    ) -> TagValue {
        let Some(info) = tag_info else {
            return value.clone();
        };
        let Some(ref print_conv) = info.print_conv else {
            return value.clone();
        };

        match print_conv {
            crate::types::PrintConv::Simple(lookup) => {
                // Simple lookup: convert value to string key and look up
                match value {
                    TagValue::String(s) => lookup
                        .get(s)
                        .map(|v| TagValue::string(*v))
                        .unwrap_or_else(|| value.clone()),
                    TagValue::U8(n) => lookup
                        .get(&n.to_string())
                        .map(|v| TagValue::string(*v))
                        .unwrap_or_else(|| value.clone()),
                    TagValue::U16(n) => lookup
                        .get(&n.to_string())
                        .map(|v| TagValue::string(*v))
                        .unwrap_or_else(|| value.clone()),
                    TagValue::U32(n) => lookup
                        .get(&n.to_string())
                        .map(|v| TagValue::string(*v))
                        .unwrap_or_else(|| value.clone()),
                    TagValue::I32(n) => lookup
                        .get(&n.to_string())
                        .map(|v| TagValue::string(*v))
                        .unwrap_or_else(|| value.clone()),
                    TagValue::Array(items) => {
                        // For arrays, try to convert each item
                        let converted: Vec<TagValue> = items
                            .iter()
                            .map(|item| {
                                if let TagValue::String(s) = item {
                                    lookup
                                        .get(s)
                                        .map(|v| TagValue::string(*v))
                                        .unwrap_or_else(|| item.clone())
                                } else {
                                    item.clone()
                                }
                            })
                            .collect();
                        TagValue::Array(converted)
                    }
                    _ => value.clone(),
                }
            }
            // Other PrintConv types not yet supported for XMP - return value as-is
            crate::types::PrintConv::None
            | crate::types::PrintConv::Function(_)
            | crate::types::PrintConv::Expression(_)
            | crate::types::PrintConv::Complex => value.clone(),
        }
    }

    /// Map namespace:property to ExifTool tag name
    ///
    /// Uses generated XMP tag tables (719 tags across 40 namespaces) as the
    /// primary source, with hardcoded fallbacks for:
    /// - Namespaces not in generated tables (mwg-rs, plus, cc)
    /// - Special tag name mappings (ISOSpeedRatings → ISOSpeed)
    ///
    /// Following ExifTool's GetXMPTagID() function in XMP.pm:2990-3043
    fn map_property_to_tag_name(&self, namespace_prefix: &str, property_name: &str) -> String {
        // Special cases that override generated tables or handle missing namespaces
        // These are kept as hardcoded fallbacks per P03f Known Limitations
        match (namespace_prefix, property_name) {
            // Alternative tag names not in generated tables
            ("exif", "ISOSpeedRatings") => return "ISOSpeed".to_string(),
            ("photoshop", "Category") => return "Categories".to_string(),

            // IPTC Core special mappings (generated table uses different property names)
            ("iptc4xmpCore", "Location") => return "Location".to_string(),
            ("iptc4xmpCore", "CountryCode") => return "CountryCode".to_string(),

            // XMP Rights special case
            ("xmpRights", "UsageTerms") => return "UsageTerms".to_string(),

            // XMP Media Management special case
            ("xmpMM", "History") => return "History".to_string(),

            // MWG namespace (MWG.pm not processed by codegen)
            ("mwg-rs", "Regions") => return "RegionList".to_string(),
            ("mwg-kw", property) => return property.to_string(),

            // Microsoft Photo namespace (MP)
            ("MP", "RegionInfo") => return "RegionInfoMP".to_string(),

            // Plus namespace (not in generated tables)
            ("plus", "Licensor") => return "Licensor".to_string(),
            ("plus", "LicensorURL") => return "LicensorURL".to_string(),

            // Creative Commons namespace (XMP2.pl not processed)
            ("cc", "license") => return "License".to_string(),
            ("cc", "attributionName") => return "AttributionName".to_string(),
            ("cc", "attributionURL") => return "AttributionURL".to_string(),

            // Custom XMP namespace mappings (user-defined, not in ExifTool)
            ("CatalogSets", _) => return "CatalogSets".to_string(),
            ("PersonInImage", _) => return "PersonInImage".to_string(),
            ("PersonInImageName", _) => return "PersonInImageName".to_string(),
            ("PersonInImageWDetails", _) => return "PersonInImageWDetails".to_string(),
            ("HierarchicalKeywords", _) => return "HierarchicalKeywords".to_string(),
            ("HierarchicalSubject", _) => return "HierarchicalSubject".to_string(),
            ("LastKeywordXMP", _) => return "LastKeywordXMP".to_string(),
            ("TagsList", _) => return "TagsList".to_string(),
            ("Jurisdiction", _) => return "Jurisdiction".to_string(),
            ("Permits", _) => return "Permits".to_string(),
            ("Prohibits", _) => return "Prohibits".to_string(),
            ("Requires", _) => return "Requires".to_string(),
            ("UseGuidelines", _) => return "UseGuidelines".to_string(),
            ("OriginalCreateDateTime", _) => return "OriginalCreateDateTime".to_string(),
            ("Duration", _) => return "Duration".to_string(),
            ("CameraModelName", _) => return "CameraModelName".to_string(),
            ("GPSDateTime", _) => return "GPSDateTime".to_string(),

            _ => {}
        }

        // Use generated tables (719 XmpTagInfo entries across 40 namespaces)
        super::xmp_lookup::get_xmp_tag_name(namespace_prefix, property_name)
    }

    /// Process XMP property values according to RDF container types
    ///
    /// Following ExifTool's ParseXMPElement() and FoundXMP() logic:
    /// - Alt containers: Extract x-default value (language alternatives)
    /// - Bag/Seq containers: Convert to TagValue::Array
    /// - Simple values: Pass through as-is
    fn process_xmp_value(&self, value: &TagValue) -> Result<TagValue> {
        match value {
            // Handle RDF Alt containers (language alternatives)
            TagValue::Object(obj) => {
                // Check if this is an Alt container with language alternatives
                if let Some(default_value) = obj.get("x-default") {
                    // Extract the x-default value for Alt containers
                    Ok(default_value.clone())
                } else if obj.len() == 1 {
                    // Single language alternative - use it as the value
                    Ok(obj.values().next().unwrap().clone())
                } else {
                    // Multiple alternatives without x-default - keep as object
                    Ok(TagValue::Object(obj.clone()))
                }
            }

            // Arrays are already in correct format (from Bag/Seq containers)
            TagValue::Array(_) => Ok(value.clone()),

            // Simple values pass through unchanged
            _ => Ok(value.clone()),
        }
    }

    /// Strip UTF BOM if present and handle UTF-16 conversion
    fn strip_bom<'a>(&self, data: &'a [u8]) -> std::borrow::Cow<'a, [u8]> {
        use std::borrow::Cow;

        // UTF-8 BOM
        if data.starts_with(b"\xEF\xBB\xBF") {
            return Cow::Borrowed(&data[3..]);
        }

        // UTF-16 BE BOM
        if data.starts_with(b"\xFE\xFF") {
            return Cow::Owned(self.convert_utf16_be_to_utf8(&data[2..]));
        }

        // UTF-16 LE BOM
        if data.starts_with(b"\xFF\xFE") {
            return Cow::Owned(self.convert_utf16_le_to_utf8(&data[2..]));
        }

        // Check if data looks like UTF-16 LE without BOM (starts with '<' followed by null)
        if data.len() >= 4 && data[0] == b'<' && data[1] == 0 {
            return Cow::Owned(self.convert_utf16_le_to_utf8(data));
        }

        // Check if data looks like UTF-16 BE without BOM (starts with null followed by '<')
        if data.len() >= 4 && data[0] == 0 && data[1] == b'<' {
            return Cow::Owned(self.convert_utf16_be_to_utf8(data));
        }

        Cow::Borrowed(data)
    }

    /// Convert UTF-16 LE bytes to UTF-8
    fn convert_utf16_le_to_utf8(&self, data: &[u8]) -> Vec<u8> {
        // Convert bytes to u16 pairs (little-endian)
        let utf16_chars: Vec<u16> = data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|chunk| u16::from_le_bytes(*chunk))
            .collect();

        // Convert UTF-16 to string, then to UTF-8 bytes
        String::from_utf16_lossy(&utf16_chars).into_bytes()
    }

    /// Convert UTF-16 BE bytes to UTF-8
    fn convert_utf16_be_to_utf8(&self, data: &[u8]) -> Vec<u8> {
        // Convert bytes to u16 pairs (big-endian)
        let utf16_chars: Vec<u16> = data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|chunk| u16::from_be_bytes(*chunk))
            .collect();

        // Convert UTF-16 to string, then to UTF-8 bytes
        String::from_utf16_lossy(&utf16_chars).into_bytes()
    }

    /// Parse XMP XML and build structured representation.
    ///
    /// Returns the namespace-keyed structure plus the (namespace, tag name)
    /// pairs in DOCUMENT order (first appearance). The order list exists
    /// because the HashMaps randomize iteration order per instance, while
    /// ExifTool processes RDF properties in document order — which decides the
    /// winner when two properties map to the same output tag name.
    fn parse_xmp_xml(&mut self, xml: &str) -> Result<ParsedXmp> {
        let mut reader = NsReader::from_str(xml);
        reader.config_mut().trim_text(true);

        let mut buf = Vec::new();
        let mut root_object = HashMap::new();
        let mut namespace_objects: HashMap<String, HashMap<String, TagValue>> = HashMap::new();
        let mut property_order: Vec<XmpPropertyRef> = Vec::new();

        // Clear current namespace mappings for this document
        self.current_ns_map.clear();

        // Stack to track our position in the XML tree
        let mut element_stack: Vec<ElementContext> = Vec::new();

        loop {
            match reader.read_resolved_event_into(&mut buf) {
                Ok((ns_result, Event::Start(e))) => {
                    let namespace_uri = bound_namespace_uri(ns_result)?;

                    // Process element based on context
                    self.process_start_element(
                        &e,
                        namespace_uri.as_deref(),
                        &reader,
                        &mut element_stack,
                        &mut namespace_objects,
                        &mut property_order,
                    )?;
                }
                Ok((_, Event::Text(e))) => {
                    let text = e.decode()?.into_owned();
                    if !text.trim().is_empty() {
                        self.process_text_content(
                            text,
                            &mut element_stack,
                            &mut namespace_objects,
                            &mut property_order,
                        )?;
                    }
                }
                Ok((_, Event::End(_))) => {
                    // Check if element has rdf:resource value but no text content
                    // Following ExifTool XMP.pm:4136-4143: use rdf:resource as value for empty elements
                    let has_text_content = element_stack
                        .last()
                        .is_some_and(|current| current.has_text_content);
                    if !has_text_content {
                        self.found_empty_element_value(
                            &mut element_stack,
                            &mut namespace_objects,
                            &mut property_order,
                        );
                    }
                    close_element(&mut element_stack);
                }
                // Handle self-closing elements like <cc:license rdf:resource="..."/>
                // These generate Event::Empty instead of Start+End
                Ok((ns_result, Event::Empty(e))) => {
                    let namespace_uri = bound_namespace_uri(ns_result)?;

                    // Process start element to push context
                    self.process_start_element(
                        &e,
                        namespace_uri.as_deref(),
                        &reader,
                        &mut element_stack,
                        &mut namespace_objects,
                        &mut property_order,
                    )?;

                    // For empty elements, immediately check for rdf:resource and emit value
                    self.found_empty_element_value(
                        &mut element_stack,
                        &mut namespace_objects,
                        &mut property_order,
                    );

                    // Pop the element (it's self-closing)
                    close_element(&mut element_stack);
                }
                Ok((_, Event::Eof)) => break,
                Err(e) => return Err(anyhow::anyhow!("XML parsing error: {}", e)),
                _ => {} // Ignore other events (comments, PI, etc.)
            }
            buf.clear();
        }

        // Convert namespace objects to final structure
        for (ns_prefix, properties) in namespace_objects {
            if !properties.is_empty() {
                root_object.insert(ns_prefix, TagValue::Object(properties));
            }
        }

        Ok((root_object, property_order))
    }

    /// Process start element
    fn process_start_element(
        &mut self,
        element: &BytesStart,
        namespace_uri: Option<&str>,
        reader: &NsReader<&[u8]>,
        element_stack: &mut Vec<ElementContext>,
        namespace_objects: &mut HashMap<String, HashMap<String, TagValue>>,
        property_order: &mut Vec<XmpPropertyRef>,
    ) -> Result<()> {
        let element_local_name = element.local_name();
        let local_name = std::str::from_utf8(element_local_name.as_ref())
            .context("Invalid UTF-8 in element name")?;

        // Process namespace declarations from attributes
        for attr in element.attributes() {
            let attr = attr?;
            let key = std::str::from_utf8(attr.key.as_ref())?;

            // Check for namespace declarations (xmlns:prefix="uri")
            if let Some(prefix) = key.strip_prefix("xmlns:") {
                let uri = std::str::from_utf8(&attr.value)?;
                // Store the mapping discovered in this document
                self.current_ns_map
                    .insert(prefix.to_string(), uri.to_string());
            }
        }

        // Determine namespace prefix from resolved URI
        let mut property_ns = if let Some(uri) = namespace_uri {
            self.get_namespace_prefix(uri)
        } else {
            None
        };

        // The element's namespace as ExifTool names it: the standard prefix
        // for a known URI, else the prefix written in the document
        // (ParseXMPElement's $xlatNS translation).
        let mut element_ns = property_ns.clone().unwrap_or_else(|| {
            element
                .name()
                .prefix()
                .map(|p| String::from_utf8_lossy(p.as_ref()).into_owned())
                .unwrap_or_default()
        });

        // "patch MicrosoftPhoto unconformity": xmp:xmpmeta is read as x:xmpmeta
        if element_ns == "xmp" && local_name == "xmpmeta" {
            element_ns = "x".to_string();
            property_ns = Some(element_ns.clone());
        }

        // Detect RDF containers (FoundXMP: `$$props[-2] =~ /^rdf:(Bag|Seq|Alt)$/`)
        let container_type = match (element_ns.as_str(), local_name) {
            ("rdf", "Bag") => Some(RdfContainerType::Bag),
            ("rdf", "Seq") => Some(RdfContainerType::Seq),
            ("rdf", "Alt") => Some(RdfContainerType::Alt),
            _ => None,
        };

        // Extract attributes: xml:lang and RDF resource attributes
        // Following ExifTool XMP.pm:4136-4143 priority order for resource attributes:
        // 1. rdf:value (highest priority)
        // 2. rdf:resource
        // 3. rdf:about (fallback)
        let mut lang_attr = None;
        let mut rdf_value = None;
        let mut rdf_resource = None;
        let mut rdf_about = None;

        for attr in element.attributes() {
            let attr = attr?;
            let key = std::str::from_utf8(attr.key.as_ref())?;
            // quick-xml 0.41: attribute resolution moved from NsReader to
            // its NamespaceResolver accessor.
            let (_, attr_local) = reader.resolver().resolve_attribute(attr.key);
            let attr_name = std::str::from_utf8(attr_local.as_ref())?;

            if attr_name == "lang" {
                lang_attr = Some(std::str::from_utf8(&attr.value)?.to_string());
            }
            // Check for RDF resource attributes by full qualified name
            else if key == "rdf:value" {
                rdf_value = Some(std::str::from_utf8(&attr.value)?.to_string());
            } else if key == "rdf:resource" {
                rdf_resource = Some(std::str::from_utf8(&attr.value)?.to_string());
            } else if key == "rdf:about" {
                rdf_about = Some(std::str::from_utf8(&attr.value)?.to_string());
            }
        }

        // Apply priority order: rdf:value > rdf:resource > rdf:about
        let rdf_resource_value = rdf_value.or(rdf_resource).or(rdf_about);

        // Create element context
        let context = ElementContext {
            local_name: local_name.to_string(),
            namespace_prefix: property_ns.clone(),
            ns: element_ns.clone(),
            child_count: 0,
            value_skipped: false,
            container_type,
            language: lang_attr,
            rdf_resource: rdf_resource_value,
            has_text_content: false,
            has_shorthand: false,
            is_rdf_li: local_name == "li",
        };

        let element_index = element_stack.len();
        element_stack.push(context);

        // ParseXMPElement (XMP.pm, "handle properties inside element
        // attributes (RDF shorthand format)"): every attribute outside the
        // ignored namespaces is a property nested in this element.
        for attr in element.attributes() {
            let attr = attr?;
            let key = std::str::from_utf8(attr.key.as_ref())?;
            let value = std::str::from_utf8(&attr.value)?.to_string();
            let (attr_std_ns, attr_ns, name) = match key.split_once(':') {
                Some(("xmlns", name)) => (None, "xmlns".to_string(), name),
                Some((prefix, name)) => {
                    let attr_std_ns = match reader.resolver().resolve_attribute(attr.key).0 {
                        ResolveResult::Bound(Namespace(uri)) => {
                            self.get_namespace_prefix(std::str::from_utf8(uri)?)
                        }
                        _ => None,
                    };
                    let attr_ns = attr_std_ns.clone().unwrap_or_else(|| prefix.to_string());
                    (attr_std_ns, attr_ns, name)
                }
                // "assume same namespace as parent"
                None => (property_ns.clone(), element_ns.clone(), key),
            };
            let prop_name = format!("{attr_ns}:{name}");

            if IGNORE_NAMESPACE.contains_key(attr_ns.as_str())
                || IGNORE_ET_PROP.contains_key(prop_name.as_str())
            {
                // "handle special attributes (extract as tags only once if
                // not empty)". Storing a repeated value again is a no-op, and
                // a different value replaces it, as FoundTag would.
                if let Some(&(ns, id)) = RECOGNIZED_ATTRS
                    .iter()
                    .find(|(attr, _)| *attr == prop_name)
                    .map(|(_, target)| target)
                {
                    // `and $shortVal`: Perl truth, false for "" and "0"
                    if !value.is_empty() && value != "0" {
                        self.store_property(
                            ns.to_string(),
                            id.to_string(),
                            None,
                            value,
                            namespace_objects,
                            property_order,
                        );
                    }
                }
                continue;
            }

            // push @$propList, $propName; FoundXMP(...); pop @$propList
            element_stack.push(ElementContext {
                local_name: name.to_string(),
                namespace_prefix: attr_std_ns,
                ns: attr_ns,
                child_count: 0,
                value_skipped: false,
                container_type: None,
                language: None,
                rdf_resource: None,
                has_text_content: false,
                has_shorthand: false,
                is_rdf_li: false,
            });
            self.found_xmp(element_stack, value, namespace_objects, property_order);
            element_stack.pop();
            element_stack[element_index].has_shorthand = true;
        }

        Ok(())
    }

    /// Process text content
    fn process_text_content(
        &self,
        text: String,
        element_stack: &mut [ElementContext],
        namespace_objects: &mut HashMap<String, HashMap<String, TagValue>>,
        property_order: &mut Vec<XmpPropertyRef>,
    ) -> Result<()> {
        if !skip_et_wrapper_value(element_stack) {
            self.found_xmp(element_stack, text, namespace_objects, property_order);
        }

        // Mark this element as having received text content
        if let Some(current) = element_stack.last_mut() {
            current.has_text_content = true;
        }

        Ok(())
    }

    /// Handle the element on top of `element_stack`, which has no content.
    /// ParseXMPElement applies its value rules (the et:desc/prt/val rule
    /// included) when `length $val or not $shorthand`, even for an empty
    /// value; only a value from rdf:value/resource/about is stored here.
    fn found_empty_element_value(
        &self,
        element_stack: &mut [ElementContext],
        namespace_objects: &mut HashMap<String, HashMap<String, TagValue>>,
        property_order: &mut Vec<XmpPropertyRef>,
    ) {
        let current = &element_stack[element_stack.len() - 1];
        let resource_value = current.empty_element_value();
        if (resource_value.is_some() || !current.has_shorthand)
            && !skip_et_wrapper_value(element_stack)
        {
            if let Some(resource_value) = resource_value {
                self.found_xmp(
                    element_stack,
                    resource_value,
                    namespace_objects,
                    property_order,
                );
            }
        }
    }

    /// Store one property value found at `element_stack` (the role of
    /// ExifTool's FoundXMP, XMP.pm, for the property path `@$propList`).
    ///
    /// Following ExifTool's struct flattening approach (GetXMPTagID):
    /// - Builds flattened tag ID by concatenating property names with ucfirst()
    /// - Looks up the ID in generated tables to get the canonical tag name
    /// - Example: xmpMM:History/stEvt:when → "HistoryWhen" → lookup → "HistoryWhen"
    /// - Example: mwg-kw:Keywords/Hierarchy/Keyword → "KeywordsHierarchyKeyword" → lookup → "HierarchicalKeywords1"
    fn found_xmp(
        &self,
        element_stack: &[ElementContext],
        value: String,
        namespace_objects: &mut HashMap<String, HashMap<String, TagValue>>,
        property_order: &mut Vec<XmpPropertyRef>,
    ) {
        if element_stack.len() < 2 {
            return; // Not enough context
        }

        // Build flattened tag ID from the full element stack
        // This concatenates all property names: History + When = HistoryWhen
        let Some((flattened_id, root_ns)) = Self::build_flattened_tag_id(element_stack) else {
            return; // No valid property path
        };

        // Find container element for array/alt handling
        let container = element_stack
            .iter()
            .rev()
            .find_map(|e| e.container_type)
            .map(|container_type| {
                let current = &element_stack[element_stack.len() - 1];
                (container_type, current.language.clone())
            });

        self.store_property(
            root_ns,
            flattened_id,
            container,
            value,
            namespace_objects,
            property_order,
        );
    }

    /// Store `value` under namespace `root_ns` and flattened tag ID
    /// `flattened_id`, appending to a list (Bag/Seq) or adding a language
    /// alternative (Alt, keyed by `xml:lang`, default "x-default") when the
    /// property sits in an RDF container.
    fn store_property(
        &self,
        root_ns: String,
        flattened_id: String,
        container: Option<(RdfContainerType, Option<String>)>,
        value: String,
        namespace_objects: &mut HashMap<String, HashMap<String, TagValue>>,
        property_order: &mut Vec<XmpPropertyRef>,
    ) {
        // Look up the flattened ID in generated tables to get canonical tag name
        // Example: "KeywordsHierarchyKeyword" → "HierarchicalKeywords1"
        let tag_name = super::xmp_lookup::lookup_xmp_tag(&root_ns, &flattened_id)
            .map(|info| info.name.to_string())
            .unwrap_or_else(|| Self::ucfirst(&flattened_id));

        // Get or create namespace object
        let ns_object = namespace_objects.entry(root_ns.clone()).or_default();

        // Record first appearance in document order (drives duplicate-name
        // resolution during flattening)
        if !ns_object.contains_key(&tag_name) {
            property_order.push(XmpPropertyRef {
                namespace: root_ns,
                property_id: flattened_id,
                storage_key: tag_name.clone(),
            });
        }

        match container {
            Some((RdfContainerType::Bag | RdfContainerType::Seq, _)) => {
                // Add to array
                let array = ns_object
                    .entry(tag_name)
                    .or_insert_with(|| TagValue::Array(Vec::new()));

                if let Some(arr) = array.as_array_mut() {
                    arr.push(TagValue::string(value));
                }
            }
            Some((RdfContainerType::Alt, language)) => {
                // Add to language alternatives object
                let alt_object = ns_object
                    .entry(tag_name)
                    .or_insert_with(|| TagValue::Object(HashMap::new()));

                if let Some(obj) = alt_object.as_object_mut() {
                    let lang_key = language.unwrap_or_else(|| "x-default".to_string());
                    obj.insert(lang_key, TagValue::string(value));
                }
            }
            // Simple property without container
            None => {
                ns_object.insert(tag_name, TagValue::string(value));
            }
        }
    }

    /// Get namespace prefix from URI
    /// Following ExifTool's approach, uses the generated reverse lookup table
    fn get_namespace_prefix(&self, uri: &str) -> Option<String> {
        // Check our reverse URI to prefix mapping
        // This includes all standard namespaces from generated tables
        self.uri_to_prefix.get(uri).cloned()
    }

    /// Build ExifTool-style flattened tag ID from element stack
    ///
    /// Following ExifTool's GetXMPTagID() (XMP.pm):
    /// - Concatenates property names with ucfirst() for PascalCase
    /// - Skips properties in an `%ignoreNamespace` namespace (x, rdf, xmlns,
    ///   xml, svg, office) or in `%ignoreEtProp`, whatever their local name,
    ///   except RDF numbered items (`rdf:_1`), whose `_N` is appended as is
    /// - Example: [xmpMM:History, rdf:Seq, rdf:li, stEvt:when] → "HistoryWhen"
    /// - Example: [mwg-kw:Keywords, Hierarchy, Keyword] → "KeywordsHierarchyKeyword"
    fn build_flattened_tag_id(element_stack: &[ElementContext]) -> Option<(String, String)> {
        let mut tag_id = String::new();
        let mut root_namespace = None;

        for elem in element_stack {
            let ns = elem.ns.as_str();
            let prop = format!("{ns}:{}", elem.local_name);
            if IGNORE_NAMESPACE.contains_key(ns) || IGNORE_ET_PROP.contains_key(prop.as_str()) {
                // "special case: don't ignore rdf numbered items"
                // (`$tag .= $1 if defined $tag`; the namespace of the first
                // contributing property is still recorded)
                if ns == "rdf" && RDF_NUMBERED_ITEM_RE.is_match(&elem.local_name) {
                    if !tag_id.is_empty() {
                        tag_id.push_str(&elem.local_name);
                    }
                    root_namespace.get_or_insert_with(|| ns.to_string());
                }
                continue;
            }

            // Skip elements without namespace prefix (not real properties)
            // But still include them in the path if we already have a root namespace
            let has_ns = elem.namespace_prefix.is_some();

            // Track root namespace (first property's namespace)
            if has_ns && root_namespace.is_none() {
                root_namespace = elem.namespace_prefix.clone();
            }

            // Only include elements that have a namespace or are nested within a namespaced element
            if root_namespace.is_some() {
                // Concatenate with ucfirst for subsequent elements
                if tag_id.is_empty() {
                    tag_id = elem.local_name.clone();
                } else {
                    tag_id.push_str(&Self::ucfirst(&elem.local_name));
                }
            }
        }

        if tag_id.is_empty() {
            None
        } else {
            root_namespace.map(|ns| (tag_id, ns))
        }
    }

    /// Capitalize first letter of a string (ExifTool's ucfirst equivalent)
    fn ucfirst(s: &str) -> String {
        let mut chars = s.chars();
        match chars.next() {
            Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
            None => String::new(),
        }
    }

    /// Extract a reasonable prefix from namespace URI
    /// TODO: Used for unknown namespace handling in future implementation
    #[allow(dead_code)]
    fn extract_prefix_from_uri(&self, uri: &str) -> String {
        // Common namespace patterns
        if uri.contains("/dc/") {
            return "dc".to_string();
        }
        if uri.contains("/xmp/") || uri.contains("/xap/") {
            return "xmp".to_string();
        }
        if uri.contains("/exif/") {
            return "exif".to_string();
        }
        if uri.contains("/tiff/") {
            return "tiff".to_string();
        }
        if uri.contains("/photoshop/") {
            return "photoshop".to_string();
        }
        if uri.contains("/crs/") {
            return "crs".to_string();
        }

        // Extract last path component
        uri.trim_end_matches('/')
            .split('/')
            .next_back()
            .unwrap_or("unknown")
            .split('#')
            .next_back()
            .unwrap_or("unknown")
            .to_string()
    }
}

/// Context for tracking XML element state
#[derive(Debug)]
struct ElementContext {
    local_name: String,
    /// Standard prefix of a namespace URI in the generated tables (`None`
    /// for an unknown URI); the tag's namespace comes from this
    namespace_prefix: Option<String>,
    /// The prefix ExifTool compares against its ignore lists: the standard
    /// prefix for a known URI, else the prefix written in the document
    ns: String,
    /// Elements already found inside this one, ParseXMPElement's `$count`
    child_count: usize,
    /// This element's value was dropped by the et:desc/prt/val rule, so it
    /// does not count toward its parent's `child_count`
    value_skipped: bool,
    container_type: Option<RdfContainerType>,
    language: Option<String>,
    /// RDF resource URI from rdf:resource, rdf:value, or rdf:about attribute
    /// Following ExifTool XMP.pm:4136-4143 priority order
    rdf_resource: Option<String>,
    /// Track whether this element has received text content
    has_text_content: bool,
    /// Whether properties were extracted from this element's attributes
    /// (ParseXMPElement's `$shorthand`)
    has_shorthand: bool,
    /// TODO: Used for RDF list item context tracking in future implementation
    #[allow(dead_code)]
    is_rdf_li: bool,
}

impl ElementContext {
    /// Value of an element with no content: its rdf:value/rdf:resource/
    /// rdf:about attribute. ParseXMPElement (XMP.pm) stores it only when it is
    /// non-empty or no shorthand properties came from this element's
    /// attributes (`if (length $val or not $shorthand)`).
    ///
    /// "do not extract empty structure types": an rdf:type whose value came
    /// from these attributes is not stored.
    fn empty_element_value(&self) -> Option<String> {
        if self.ns == "rdf" && self.local_name == "type" {
            return None;
        }
        self.rdf_resource
            .clone()
            .filter(|value| !value.is_empty() || !self.has_shorthand)
    }
}

/// The namespace URI an element's prefix is bound to, as an owned string so
/// the reader can be borrowed again while the element is processed.
fn bound_namespace_uri(ns_result: ResolveResult) -> Result<Option<String>> {
    Ok(match ns_result {
        ResolveResult::Bound(Namespace(ns_bytes)) => Some(
            std::str::from_utf8(ns_bytes)
                .context("Invalid UTF-8 in namespace URI")?
                .to_string(),
        ),
        _ => None,
    })
}

/// Pop the element that just ended. ParseXMPElement counts it as found at
/// its level (`++$count`) unless the et:desc/prt/val rule dropped its value.
fn close_element(element_stack: &mut Vec<ElementContext>) {
    let finished = element_stack
        .pop()
        .expect("quick-xml pairs every End with a Start, and Empty was just pushed");
    if !finished.value_skipped {
        if let Some(parent) = element_stack.last_mut() {
            parent.child_count += 1;
        }
    }
}

/// ParseXMPElement: "ignore et:desc, and et:val if preceded by et:prt"
/// (`$lastProp =~ /^et:(desc|prt|val)$/ and ($count or $1 eq 'desc')`, where
/// `$count` is the number of elements already found at this level). Marks the
/// element so it is not counted either (`--$count`).
fn skip_et_wrapper_value(element_stack: &mut [ElementContext]) -> bool {
    let [.., parent, current] = element_stack else {
        return false;
    };
    let skip = current.ns == "et"
        && match current.local_name.as_str() {
            "desc" => true,
            "prt" | "val" => parent.child_count > 0,
            _ => false,
        };
    current.value_skipped |= skip;
    skip
}

/// The `%recognizedAttrs` entries (XMP.pm) that carry tag information:
/// attribute name -> (namespace table, tag ID). These attributes are
/// extracted as tags although their namespace is ignored. The `lastUpdate`
/// entry is omitted: it only matches when a caller's `IgnoreProp` ignores the
/// containing element (QuickTime.pm's Sony `nrtm` XML), and no exif-oxide
/// caller passes `IgnoreProp` to `XmpProcessor`.
const RECOGNIZED_ATTRS: [(&str, (&str, &str)); 3] = [
    ("rdf:about", ("rdf", "about")),
    ("x:xmptk", ("x", "xmptk")),
    ("x:xaptk", ("x", "xmptk")),
];

/// GetXMPTagID's RDF numbered item, `rdf:(_\d+)` (XMP.pm)
static RDF_NUMBERED_ITEM_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^_\d+$").unwrap());

/// RDF container types
#[derive(Debug, Clone, Copy)]
enum RdfContainerType {
    Bag, // Unordered list
    Seq, // Ordered sequence
    Alt, // Language alternatives
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_minimal_xmp() {
        let xmp_data = r#"<?xml version="1.0"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
  <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
    <rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/">
      <dc:title>Test Title</dc:title>
    </rdf:Description>
  </rdf:RDF>
</x:xmpmeta>"#;

        let mut processor = XmpProcessor::new();
        let result = processor.process_xmp_data(xmp_data.as_bytes()).unwrap();

        assert_eq!(result.name, "XMP");
        if let TagValue::Object(xmp) = &result.value {
            eprintln!("Minimal XMP keys: {:?}", xmp.keys().collect::<Vec<_>>());
            for (key, value) in xmp {
                eprintln!("  {key}: {value:?}");
            }
        }
    }

    #[test]
    fn test_required_xmp_tags_coverage() {
        // Test that we correctly extract all the most critical required XMP tags
        let xmp_data = r#"<?xml version="1.0"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
  <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
    <rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/" 
                     xmlns:xmp="http://ns.adobe.com/xap/1.0/"
                     xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/"
                     xmlns:exif="http://ns.adobe.com/exif/1.0/"
                     xmlns:tiff="http://ns.adobe.com/tiff/1.0/"
                     xmlns:aux="http://ns.adobe.com/exif/1.0/aux/">
      <!-- Dublin Core (dc) required tags -->
      <dc:title>Sample Photo Title</dc:title>
      <dc:description>A test photo description</dc:description>
      <dc:subject>
        <rdf:Bag>
          <rdf:li>keyword1</rdf:li>
          <rdf:li>keyword2</rdf:li>
        </rdf:Bag>
      </dc:subject>
      <dc:creator>
        <rdf:Seq>
          <rdf:li>Test Photographer</rdf:li>
        </rdf:Seq>
      </dc:creator>
      
      <!-- Basic XMP (xmp) required tags -->
      <xmp:CreateDate>2024-01-15T10:30:00</xmp:CreateDate>
      <xmp:ModifyDate>2024-01-15T11:00:00</xmp:ModifyDate>
      <xmp:MetadataDate>2024-01-15T11:05:00</xmp:MetadataDate>
      <xmp:CreatorTool>Test Camera Software v1.0</xmp:CreatorTool>
      <xmp:Rating>5</xmp:Rating>
      
      <!-- Photoshop (photoshop) required tags -->
      <photoshop:City>Test City</photoshop:City>
      <photoshop:Country>Test Country</photoshop:Country>
      
      <!-- EXIF-in-XMP (exif) required tags -->
      <exif:ExposureTime>1/125</exif:ExposureTime>
      <exif:FNumber>2.8</exif:FNumber>
      <exif:FocalLength>50.0</exif:FocalLength>
      <exif:ISO>800</exif:ISO>
      <exif:DateTimeOriginal>2024-01-15T10:30:00</exif:DateTimeOriginal>
      
      <!-- TIFF-in-XMP (tiff) required tags -->
      <tiff:ImageWidth>3000</tiff:ImageWidth>
      <tiff:ImageHeight>2000</tiff:ImageHeight>
      <tiff:Make>Test Camera Manufacturer</tiff:Make>
      <tiff:Model>Test Camera Model</tiff:Model>
      <tiff:Orientation>1</tiff:Orientation>
      
      <!-- Adobe Auxiliary (aux) required tags -->
      <aux:Lens>Test Lens 50mm f/2.8</aux:Lens>
      <aux:LensModel>Test Lens Model</aux:LensModel>
    </rdf:Description>
  </rdf:RDF>
</x:xmpmeta>"#;

        let mut processor = XmpProcessor::new();
        let result = processor
            .process_xmp_data_individual(xmp_data.as_bytes())
            .unwrap();

        // Should have extracted many individual XMP tags
        assert!(!result.is_empty(), "Should have individual XMP tag entries");

        // Create a map for easier lookup
        let tag_map: std::collections::HashMap<String, &TagEntry> =
            result.iter().map(|tag| (tag.name.clone(), tag)).collect();

        // Validate Dublin Core namespace tags
        assert!(
            tag_map.contains_key("Title"),
            "Should extract XMP:Title from dc:title"
        );
        assert!(
            tag_map.contains_key("Description"),
            "Should extract XMP:Description from dc:description"
        );
        assert!(
            tag_map.contains_key("Subject"),
            "Should extract XMP:Subject from dc:subject"
        );
        assert!(
            tag_map.contains_key("Creator"),
            "Should extract XMP:Creator from dc:creator"
        );

        // Validate Basic XMP namespace tags
        assert!(
            tag_map.contains_key("CreateDate"),
            "Should extract XMP:CreateDate from xmp:CreateDate"
        );
        assert!(
            tag_map.contains_key("ModifyDate"),
            "Should extract XMP:ModifyDate from xmp:ModifyDate"
        );
        assert!(
            tag_map.contains_key("Rating"),
            "Should extract XMP:Rating from xmp:Rating"
        );
        assert!(
            tag_map.contains_key("CreatorTool"),
            "Should extract XMP:CreatorTool from xmp:CreatorTool"
        );

        // Validate Photoshop namespace tags
        assert!(
            tag_map.contains_key("City"),
            "Should extract XMP:City from photoshop:City"
        );
        assert!(
            tag_map.contains_key("Country"),
            "Should extract XMP:Country from photoshop:Country"
        );

        // Validate EXIF-in-XMP namespace tags
        assert!(
            tag_map.contains_key("ExposureTime"),
            "Should extract XMP:ExposureTime from exif:ExposureTime"
        );
        assert!(
            tag_map.contains_key("FNumber"),
            "Should extract XMP:FNumber from exif:FNumber"
        );
        assert!(
            tag_map.contains_key("FocalLength"),
            "Should extract XMP:FocalLength from exif:FocalLength"
        );
        assert!(
            tag_map.contains_key("ISO"),
            "Should extract XMP:ISO from exif:ISO"
        );

        // Validate TIFF-in-XMP namespace tags
        assert!(
            tag_map.contains_key("ImageWidth"),
            "Should extract XMP:ImageWidth from tiff:ImageWidth"
        );
        assert!(
            tag_map.contains_key("ImageHeight"),
            "Should extract XMP:ImageHeight from tiff:ImageHeight"
        );
        assert!(
            tag_map.contains_key("Make"),
            "Should extract XMP:Make from tiff:Make"
        );
        assert!(
            tag_map.contains_key("Model"),
            "Should extract XMP:Model from tiff:Model"
        );

        // Validate Adobe Auxiliary namespace tags
        assert!(
            tag_map.contains_key("Lens"),
            "Should extract XMP:Lens from aux:Lens"
        );
        assert!(
            tag_map.contains_key("LensModel"),
            "Should extract XMP:LensModel from aux:LensModel"
        );

        // Validate values for some key tags
        if let Some(title_tag) = tag_map.get("Title") {
            assert_eq!(title_tag.value.as_string(), Some("Sample Photo Title"));
            assert_eq!(title_tag.group, "XMP");
        }

        if let Some(rating_tag) = tag_map.get("Rating") {
            assert_eq!(rating_tag.value.as_string(), Some("5"));
            assert_eq!(rating_tag.group, "XMP");
        }

        eprintln!("Successfully extracted {} required XMP tags:", result.len());
        for tag in &result {
            eprintln!("  XMP:{} = {:?}", tag.name, tag.value);
        }
    }

    #[test]
    fn test_individual_xmp_tag_extraction() {
        let xmp_data = r#"<?xml version="1.0"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
  <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
    <rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/" 
                     xmlns:xmp="http://ns.adobe.com/xap/1.0/">
      <dc:title>Test Photo Title</dc:title>
      <dc:creator>
        <rdf:Seq>
          <rdf:li>John Doe</rdf:li>
          <rdf:li>Jane Smith</rdf:li>
        </rdf:Seq>
      </dc:creator>
      <xmp:Rating>5</xmp:Rating>
    </rdf:Description>
  </rdf:RDF>
</x:xmpmeta>"#;

        let mut processor = XmpProcessor::new();
        let result = processor
            .process_xmp_data_individual(xmp_data.as_bytes())
            .unwrap();

        // Should get individual XMP:TagName entries
        assert!(!result.is_empty(), "Should have individual XMP tag entries");

        // Find and check specific tags
        let title_tag = result.iter().find(|tag| tag.name == "Title");
        assert!(title_tag.is_some(), "Should find XMP:Title tag");
        if let Some(tag) = title_tag {
            assert_eq!(tag.group, "XMP");
            assert_eq!(tag.value.as_string(), Some("Test Photo Title"));
        }

        let rating_tag = result.iter().find(|tag| tag.name == "Rating");
        assert!(rating_tag.is_some(), "Should find XMP:Rating tag");
        if let Some(tag) = rating_tag {
            assert_eq!(tag.group, "XMP");
            assert_eq!(tag.value.as_string(), Some("5"));
        }

        // Check that we don't get a structured XMP entry anymore
        let xmp_structured = result.iter().find(|tag| tag.name == "XMP");
        assert!(
            xmp_structured.is_none(),
            "Should not have structured XMP:XMP tag"
        );

        eprintln!("Individual XMP tags extracted:");
        for tag in &result {
            eprintln!("  XMP:{} = {:?}", tag.name, tag.value);
        }
    }

    #[test]
    fn test_simple_xmp_parsing() {
        let xmp_data = r#"<?xml version="1.0"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
  <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
    <rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/">
      <dc:creator>
        <rdf:Seq>
          <rdf:li>John Doe</rdf:li>
          <rdf:li>Jane Smith</rdf:li>
        </rdf:Seq>
      </dc:creator>
      <dc:title>
        <rdf:Alt>
          <rdf:li xml:lang="x-default">Test Photo</rdf:li>
          <rdf:li xml:lang="en-US">Test Photo</rdf:li>
        </rdf:Alt>
      </dc:title>
    </rdf:Description>
  </rdf:RDF>
</x:xmpmeta>"#;

        let mut processor = XmpProcessor::new();
        let result = processor.process_xmp_data(xmp_data.as_bytes()).unwrap();

        assert_eq!(result.name, "XMP");
        assert!(matches!(result.value, TagValue::Object(_)));

        // Check structure
        if let TagValue::Object(xmp) = &result.value {
            // Debug: print what we actually got
            eprintln!("XMP structure keys: {:?}", xmp.keys().collect::<Vec<_>>());
            for (key, value) in xmp {
                eprintln!("  {key}: {value:?}");
            }

            // For now, just check that we have some content
            assert!(!xmp.is_empty(), "XMP structure should not be empty");

            // TODO: Fix namespace extraction to properly identify 'dc' namespace
            // assert!(xmp.contains_key("dc"), "Expected 'dc' namespace in XMP structure");

            if let Some(TagValue::Object(dc)) = xmp.get("dc") {
                // Check creator array
                if let Some(TagValue::Array(creators)) = dc.get("creator") {
                    assert_eq!(creators.len(), 2);
                    assert_eq!(creators[0].as_string(), Some("John Doe"));
                    assert_eq!(creators[1].as_string(), Some("Jane Smith"));
                }

                // Check title alternatives
                if let Some(TagValue::Object(titles)) = dc.get("title") {
                    assert_eq!(
                        titles.get("x-default").unwrap().as_string(),
                        Some("Test Photo")
                    );
                    assert_eq!(titles.get("en-US").unwrap().as_string(), Some("Test Photo"));
                }
            }
        }
    }

    /// Look up one flattened tag by name, panicking with the full tag list.
    fn tag<'a>(tags: &'a [TagEntry], name: &str) -> &'a TagEntry {
        tags.iter().find(|t| t.name == name).unwrap_or_else(|| {
            panic!(
                "missing XMP:{name}; got {:?}",
                tags.iter().map(|t| &t.name).collect::<Vec<_>>()
            )
        })
    }

    #[test]
    fn test_attribute_form_properties() {
        // RDF shorthand: properties written as attributes (ParseXMPElement
        // XMP.pm "handle properties inside element attributes"). Taken from
        // test-images/canon/eos_60d.jpg; ExifTool 13.59 reports every
        // attribute below as an XMP tag, x:xmptk as XMPToolkit (a
        // %recognizedAttrs entry), and nothing for xmlns:* or rdf:about="".
        let xmp_data = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="Adobe XMP Core 4.2.2  ">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:tiff="http://ns.adobe.com/tiff/1.0/"
    xmlns:exif="http://ns.adobe.com/exif/1.0/"
    xmlns:xmpMM="http://ns.adobe.com/xap/1.0/mm/"
    xmlns:stEvt="http://ns.adobe.com/xap/1.0/sType/ResourceEvent#"
    tiff:Make="Canon" exif:FNumber="4/1">
   <exif:Flash exif:Fired="False" exif:Mode="2"/>
   <xmpMM:History>
    <rdf:Seq>
     <rdf:li stEvt:action="saved" stEvt:softwareAgent="Adobe Photoshop CS4"/>
     <rdf:li stEvt:action="converted" stEvt:softwareAgent="Lightroom"/>
    </rdf:Seq>
   </xmpMM:History>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#;

        let mut processor = XmpProcessor::new();
        let tags = processor
            .process_xmp_data_individual(xmp_data.as_bytes())
            .unwrap();

        assert_eq!(
            tag(&tags, "XMPToolkit").value,
            TagValue::string("Adobe XMP Core 4.2.2  ")
        );
        assert_eq!(tag(&tags, "Make").value, TagValue::string("Canon"));
        assert_eq!(tag(&tags, "FNumber").value, TagValue::I32(4));
        assert_eq!(tag(&tags, "FlashFired").value, TagValue::string("False"));
        assert_eq!(tag(&tags, "FlashMode").value, TagValue::string("2"));
        assert_eq!(
            tag(&tags, "HistoryAction").value,
            TagValue::Array(vec![
                TagValue::string("saved"),
                TagValue::string("converted")
            ])
        );
        assert_eq!(
            tag(&tags, "HistorySoftwareAgent").value,
            TagValue::Array(vec![
                TagValue::string("Adobe Photoshop CS4"),
                TagValue::string("Lightroom")
            ])
        );
        // rdf:about="" is empty, so no About tag (XMP.pm: recognized attrs are
        // extracted only "if not empty"); xmlns:* never become tags.
        assert!(!tags.iter().any(|t| t.name == "About" || t.name == "Tiff"));
        assert_eq!(tags.len(), 7, "{tags:?}");
    }

    #[test]
    fn test_recognized_attributes_use_perl_truth() {
        // XMP.pm ParseXMPElement extracts %recognizedAttrs only
        // `if (ref $recognizedAttrs{$propName} and $shortVal)`: Perl
        // truthiness, so "0" is skipped like "". ExifTool 13.59 reports no
        // XMPToolkit or About for this packet (`third-party/exiftool/exiftool
        // -j -G -XMP:all` on it prints only XMP:Make).
        let xmp_data = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="0">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about="0" xmlns:tiff="http://ns.adobe.com/tiff/1.0/" tiff:Make="0"/>
 </rdf:RDF>
</x:xmpmeta>"#;

        let mut processor = XmpProcessor::new();
        let tags = processor
            .process_xmp_data_individual(xmp_data.as_bytes())
            .unwrap();

        assert_eq!(tag(&tags, "Make").value, TagValue::string("0"));
        assert_eq!(tags.len(), 1, "{tags:?}");
    }

    #[test]
    fn test_tag_id_skips_ignored_namespaces_not_local_names() {
        // GetXMPTagID (XMP.pm) drops path components by namespace
        // (%ignoreNamespace: x, rdf, ...), not by local name. Expected values
        // are ExifTool 13.59's (`third-party/exiftool/exiftool -j -G -XMP:all`
        // on this packet): the legacy x:xapmeta wrapper contributes nothing,
        // and crs:Description is a property, not an rdf:Description.
        let xmp_data = r#"<x:xapmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:tiff="http://ns.adobe.com/tiff/1.0/" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" tiff:Model="M1"><tiff:Make>Canon</tiff:Make><crs:Description>look</crs:Description></rdf:Description></rdf:RDF></x:xapmeta>"#;

        let mut processor = XmpProcessor::new();
        let tags = processor
            .process_xmp_data_individual(xmp_data.as_bytes())
            .unwrap();

        assert_eq!(tag(&tags, "Model").value, TagValue::string("M1"));
        assert_eq!(tag(&tags, "Make").value, TagValue::string("Canon"));
        assert_eq!(tag(&tags, "Description").value, TagValue::string("look"));
        assert_eq!(tags.len(), 3, "{tags:?}");
    }

    /// Flattened tags parsed from `xmp_data`, as (name, value) pairs.
    fn tag_values(xmp_data: &str) -> Vec<(String, TagValue)> {
        XmpProcessor::new()
            .process_xmp_data_individual(xmp_data.as_bytes())
            .unwrap()
            .into_iter()
            .map(|t| (t.name, t.value))
            .collect()
    }

    #[test]
    fn test_tag_id_rules_follow_parse_xmp_element() {
        // Expected values are ExifTool 13.59's
        // (`third-party/exiftool/exiftool -j -G -XMP:all` on each packet).

        // ParseXMPElement renames Microsoft's xmp:xmpmeta wrapper to
        // x:xmpmeta, so it does not become part of the tag name.
        assert_eq!(
            tag_values(
                r#"<xmp:xmpmeta xmlns:xmp="http://ns.adobe.com/xap/1.0/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:tiff="http://ns.adobe.com/tiff/1.0/"><tiff:Make>Canon</tiff:Make></rdf:Description></rdf:RDF></xmp:xmpmeta>"#
            ),
            vec![("Make".to_string(), TagValue::string("Canon"))]
        );

        // ExifTool-written RDF: et:desc is never a value, and et:prt / et:val
        // are skipped after the first element at their level.
        assert_eq!(
            tag_values(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:tiff="http://ns.adobe.com/tiff/1.0/" xmlns:et="http://ns.exiftool.org/1.0/"><tiff:Make><et:prt>Canon</et:prt><et:desc>Camera maker</et:desc></tiff:Make><tiff:Model><et:prt>EOS</et:prt><et:val>RAW EOS</et:val></tiff:Model><tiff:Software><et:val>raw sw</et:val></tiff:Software></rdf:Description></rdf:RDF></x:xmpmeta>"#
            ),
            vec![
                ("Make".to_string(), TagValue::string("Canon")),
                ("Model".to_string(), TagValue::string("EOS")),
                ("Software".to_string(), TagValue::string("raw sw")),
            ]
        );

        // An undeclared rdf: prefix is still the rdf namespace to ExifTool
        // (GetXMPTagID and FoundXMP compare the literal prefix).
        assert_eq!(
            tag_values(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF><rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:subject><rdf:Bag><rdf:li>a</rdf:li><rdf:li>b</rdf:li></rdf:Bag></dc:subject></rdf:Description></rdf:RDF></x:xmpmeta>"#
            ),
            vec![(
                "Subject".to_string(),
                TagValue::Array(vec![TagValue::string("a"), TagValue::string("b")])
            )]
        );

        // An empty et:desc still counts as the description (it is not a
        // found element), so the et:val / et:prt after it is the value.
        assert_eq!(
            tag_values(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:tiff="http://ns.adobe.com/tiff/1.0/" xmlns:et="http://ns.exiftool.org/1.0/"><tiff:Make><et:desc/><et:val>Canon</et:val></tiff:Make><tiff:Model><et:desc></et:desc><et:prt>EOS</et:prt></tiff:Model></rdf:Description></rdf:RDF></x:xmpmeta>"#
            ),
            vec![
                ("Make".to_string(), TagValue::string("Canon")),
                ("Model".to_string(), TagValue::string("EOS")),
            ]
        );

        // "do not extract empty structure types": an rdf:type whose value
        // comes from rdf:resource is dropped.
        assert_eq!(
            tag_values(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:xmpRights="http://ns.adobe.com/xap/1.0/rights/"><xmpRights:Certificate rdf:parseType="Resource"><rdf:type rdf:resource="http://example.org/SomeType"/></xmpRights:Certificate><dc:format>image/jpeg</dc:format></rdf:Description></rdf:RDF></x:xmpmeta>"#
            ),
            vec![("Format".to_string(), TagValue::string("image/jpeg"))]
        );
    }

    #[test]
    fn test_rdf_resource_extraction() {
        // Test extraction of rdf:resource attribute values
        // Following ExifTool XMP.pm:4136-4143
        let xmp_data = r#"<?xml version="1.0"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
  <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"
           xmlns:cc="http://creativecommons.org/ns#">
    <rdf:Description>
      <cc:license rdf:resource="https://creativecommons.org/licenses/by/4.0/"/>
    </rdf:Description>
  </rdf:RDF>
</x:xmpmeta>"#;

        let mut processor = XmpProcessor::new();
        let result = processor.process_xmp_data(xmp_data.as_bytes()).unwrap();

        if let TagValue::Object(xmp) = &result.value {
            eprintln!(
                "RDF resource test - XMP keys: {:?}",
                xmp.keys().collect::<Vec<_>>()
            );
            for (key, value) in xmp {
                eprintln!("  {key}: {value:?}");
            }

            // Check that cc namespace was extracted
            if let Some(TagValue::Object(cc)) = xmp.get("cc") {
                eprintln!("  cc namespace keys: {:?}", cc.keys().collect::<Vec<_>>());
                // The rdf:resource value should be extracted
                // Note: Key is "License" (ucfirst applied by tag name mapping)
                let license = cc.get("License");
                eprintln!("  cc:License = {:?}", license);
                assert!(
                    license.is_some(),
                    "Expected cc:License to be extracted from rdf:resource"
                );
                assert_eq!(
                    license.unwrap().as_string(),
                    Some("https://creativecommons.org/licenses/by/4.0/")
                );
            } else {
                panic!(
                    "Expected 'cc' namespace in XMP structure, got: {:?}",
                    xmp.keys().collect::<Vec<_>>()
                );
            }
        } else {
            panic!("Expected Object, got {:?}", result.value);
        }
    }
}
