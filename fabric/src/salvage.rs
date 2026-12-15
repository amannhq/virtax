const HEADER: usize = 19;
const UPDATE: u8 = 2;
const MP_REACH: u8 = 14;
const MP_UNREACH: u8 = 15;
const OPTIONAL: u8 = 0x80;
const EXTENDED_LENGTH: u8 = 0x10;

fn length_at(bytes: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_be_bytes([
        *bytes.get(at)?,
        *bytes.get(at + 1)?,
    ])))
}

fn update(marker: &[u8], withdrawn: &[u8], attributes: &[u8]) -> Option<Vec<u8>> {
    let length = HEADER + 2 + withdrawn.len() + 2 + attributes.len();
    let mut out = Vec::with_capacity(length);
    out.extend_from_slice(marker);
    out.extend_from_slice(&u16::try_from(length).ok()?.to_be_bytes());
    out.push(UPDATE);
    out.extend_from_slice(&u16::try_from(withdrawn.len()).ok()?.to_be_bytes());
    out.extend_from_slice(withdrawn);
    out.extend_from_slice(&u16::try_from(attributes.len()).ok()?.to_be_bytes());
    out.extend_from_slice(attributes);
    Some(out)
}

fn unreach(value: &[u8]) -> Option<Vec<u8>> {
    let mut attribute = vec![OPTIONAL | EXTENDED_LENGTH, MP_UNREACH];
    attribute.extend_from_slice(&u16::try_from(value.len()).ok()?.to_be_bytes());
    attribute.extend_from_slice(value);
    Some(attribute)
}

/// The UPDATEs that withdraw every route an unreadable UPDATE names, for RFC 7606's
/// treat-as-withdraw: `None` when the routes it names cannot be found in it, or
/// when it holds more than one MP_REACH or MP_UNREACH (RFC 7606 3(g)).
#[must_use]
pub fn as_withdrawn(frame: &[u8]) -> Option<Vec<Vec<u8>>> {
    let marker = frame.get(..16)?;
    let body = frame.get(HEADER..)?;
    let withdrawn_length = length_at(body, 0)?;
    let withdrawn = body.get(2..2 + withdrawn_length)?;
    let rest = body.get(2 + withdrawn_length..)?;
    let attributes_length = length_at(rest, 0)?;
    let attributes = rest.get(2..2 + attributes_length)?;
    let nlri = rest.get(2 + attributes_length..)?;

    let mut withdrawing = withdrawn.to_vec();
    withdrawing.extend_from_slice(nlri);
    let mut updates = vec![update(marker, &withdrawing, &[])?];
    let (mut reaches, mut unreaches) = (0, 0);
    let mut at = 0;
    while at < attributes.len() {
        let flags = *attributes.get(at)?;
        let kind = *attributes.get(at + 1)?;
        let (length, start) = if flags & EXTENDED_LENGTH == 0 {
            (usize::from(*attributes.get(at + 2)?), at + 3)
        } else {
            (length_at(attributes, at + 2)?, at + 4)
        };
        let value = attributes.get(start..start + length)?;
        match kind {
            MP_REACH => {
                reaches += 1;
                let family = value.get(..3)?;
                let next_hop = usize::from(*value.get(3)?);
                let reached = value.get(4 + next_hop + 1..)?;
                let mut withdrawing = family.to_vec();
                withdrawing.extend_from_slice(reached);
                updates.push(update(marker, &[], &unreach(&withdrawing)?)?);
            }
            MP_UNREACH => {
                unreaches += 1;
                value.get(..3)?;
                updates.push(update(marker, &[], &unreach(value)?)?);
            }
            _ => {}
        }
        at = start + length;
    }
    (reaches <= 1 && unreaches <= 1).then_some(updates)
}
