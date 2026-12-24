// Bundled curated synthetic positive & negative FHIR R4 showcase examples
// for `fhirpack validate --example <id>` and SDK smoke checks.

export const EXAMPLES = {
  'condition-valid': {
    preset: 'us-core-8.0.1',
    profile: 'http://hl7.org/fhir/us/core/StructureDefinition/us-core-condition-encounter-diagnosis',
    expectedValid: true,
    description: 'Valid US Core Condition (Encounter Diagnosis) with SNOMED CT 22298006 (Myocardial infarction)',
    resource: {
      resourceType: 'Condition',
      id: 'example-mi',
      meta: {
        profile: ['http://hl7.org/fhir/us/core/StructureDefinition/us-core-condition-encounter-diagnosis'],
      },
      clinicalStatus: {
        coding: [{
          system: 'http://terminology.hl7.org/CodeSystem/condition-clinical',
          code: 'active',
          display: 'Active',
        }],
      },
      verificationStatus: {
        coding: [{
          system: 'http://terminology.hl7.org/CodeSystem/condition-ver-status',
          code: 'confirmed',
          display: 'Confirmed',
        }],
      },
      category: [{
        coding: [{
          system: 'http://terminology.hl7.org/CodeSystem/condition-category',
          code: 'encounter-diagnosis',
          display: 'Encounter Diagnosis',
        }],
      }],
      code: {
        coding: [{
          system: 'http://snomed.info/sct',
          code: '22298006',
          display: 'Myocardial infarction',
        }],
        text: 'Myocardial infarction',
      },
      subject: { reference: 'Patient/example' },
    },
  },

  'condition-invalid': {
    preset: 'us-core-8.0.1',
    profile: 'http://hl7.org/fhir/us/core/StructureDefinition/us-core-condition-encounter-diagnosis',
    expectedValid: false,
    description: 'Broken US Core Condition missing required subject and carrying invalid SNOMED code',
    resource: {
      resourceType: 'Condition',
      id: 'example-mi-broken',
      category: [{
        coding: [{
          system: 'http://terminology.hl7.org/CodeSystem/condition-category',
          code: 'encounter-diagnosis',
        }],
      }],
      code: {
        coding: [{
          system: 'http://snomed.info/sct',
          code: '999999999999999999',
          display: 'Nonexistent code',
        }],
      },
    },
  },

  'patient-valid': {
    preset: 'us-core-8.0.1',
    profile: 'http://hl7.org/fhir/us/core/StructureDefinition/us-core-patient',
    expectedValid: true,
    description: 'Valid US Core 8.0.1 Patient',
    resource: {
      resourceType: 'Patient',
      id: 'example-us-patient',
      meta: {
        profile: ['http://hl7.org/fhir/us/core/StructureDefinition/us-core-patient'],
      },
      identifier: [{
        system: 'http://hospital.example.org/mrn',
        value: '1032702',
      }],
      name: [{
        family: 'Shaw',
        given: ['Amy', 'V.'],
      }],
      gender: 'female',
      birthDate: '1987-02-20',
    },
  },

  'patient-invalid': {
    preset: 'us-core-8.0.1',
    profile: 'http://hl7.org/fhir/us/core/StructureDefinition/us-core-patient',
    expectedValid: false,
    description: 'Broken US Core Patient missing required identifier',
    resource: {
      resourceType: 'Patient',
      id: 'example-us-patient-broken',
      name: [{ family: 'Shaw', given: ['Amy'] }],
      gender: 'female',
    },
  },

  'lab-loinc': {
    preset: 'us-core-8.0.1',
    profile: 'http://hl7.org/fhir/us/core/StructureDefinition/us-core-observation-lab',
    expectedValid: true,
    description: 'Valid US Core Lab Observation with LOINC 718-7 (Hemoglobin) and UCUM g/dL',
    resource: {
      resourceType: 'Observation',
      id: 'example-hgb',
      meta: {
        profile: ['http://hl7.org/fhir/us/core/StructureDefinition/us-core-observation-lab'],
      },
      status: 'final',
      category: [{
        coding: [{
          system: 'http://terminology.hl7.org/CodeSystem/observation-category',
          code: 'laboratory',
          display: 'Laboratory',
        }],
      }],
      code: {
        coding: [{
          system: 'http://loinc.org',
          code: '718-7',
          display: 'Hemoglobin [Mass/volume] in Blood',
        }],
        text: 'Hemoglobin',
      },
      subject: { reference: 'Patient/example' },
      effectiveDateTime: '2025-09-01T09:30:00Z',
      valueQuantity: {
        value: 14.2,
        unit: 'g/dL',
        system: 'http://unitsofmeasure.org',
        code: 'g/dL',
      },
    },
  },

  'medication-listed': {
    preset: 'us-core-8.0.1',
    profile: 'http://hl7.org/fhir/us/core/StructureDefinition/us-core-medicationrequest',
    expectedValid: true,
    description: 'Valid US Core MedicationRequest with listed RxNorm 206765 (79k VSAC ValueSet)',
    resource: {
      resourceType: 'MedicationRequest',
      id: 'example-medrx',
      meta: {
        profile: ['http://hl7.org/fhir/us/core/StructureDefinition/us-core-medicationrequest'],
      },
      status: 'active',
      intent: 'order',
      medicationCodeableConcept: {
        coding: [{
          system: 'http://www.nlm.nih.gov/research/umls/rxnorm',
          code: '206765',
          display: 'lisinopril 10 MG Oral Tablet [Prinivil]',
        }],
        text: 'lisinopril 10 MG Oral Tablet [Prinivil]',
      },
      subject: { reference: 'Patient/example' },
      authoredOn: '2025-09-01',
      requester: { reference: 'Practitioner/example' },
    },
  },

  'au-patient': {
    preset: 'au-core-2.0.0',
    profile: 'http://hl7.org.au/fhir/core/StructureDefinition/au-core-patient',
    expectedValid: true,
    description: 'Valid AU Core 2.0.0 Patient',
    resource: {
      resourceType: 'Patient',
      id: 'example-au-patient',
      meta: {
        profile: ['http://hl7.org.au/fhir/core/StructureDefinition/au-core-patient'],
      },
      identifier: [{
        type: {
          coding: [{
            system: 'http://terminology.hl7.org/CodeSystem/v2-0203',
            code: 'NI',
          }],
        },
        system: 'http://ns.electronichealth.net.au/id/hi/ihi/1.0',
        value: '8003608833357361',
      }],
      name: [{ family: 'Danvers', given: ['Carol'] }],
      gender: 'female',
      birthDate: '1980-05-12',
    },
  },

  'ch-patient': {
    preset: 'ch-core-6.0.0',
    profile: 'http://fhir.ch/ig/ch-core/StructureDefinition/ch-core-patient',
    expectedValid: true,
    description: 'Valid CH Core 6.0.0 Patient with Swiss address',
    resource: {
      resourceType: 'Patient',
      id: 'example-ch-patient',
      meta: {
        profile: ['http://fhir.ch/ig/ch-core/StructureDefinition/ch-core-patient'],
      },
      name: [{ family: 'Muster', given: ['Franz'] }],
      gender: 'male',
      birthDate: '1995-01-27',
      address: [{
        line: ['Bahnhofstrasse 1'],
        city: 'Zürich',
        postalCode: '8001',
        country: 'CH',
      }],
    },
  },

  'de-coverage': {
    preset: 'de-basisprofil-1.5.4',
    profile: 'http://fhir.de/StructureDefinition/coverage-de-gkv',
    expectedValid: true,
    description: 'Valid DE Basisprofil R4 GKV Coverage',
    resource: {
      resourceType: 'Coverage',
      id: 'example-de-gkv',
      meta: {
        profile: ['http://fhir.de/StructureDefinition/coverage-de-gkv'],
      },
      identifier: [{
        system: 'http://fhir.de/sid/gkv/kvid-10',
        value: 'A123456789',
      }],
      status: 'active',
      type: {
        coding: [{
          system: 'http://fhir.de/CodeSystem/versicherungsart-de-basis',
          code: 'GKV',
        }],
      },
      beneficiary: { reference: 'Patient/example' },
      payor: [{ display: 'AOK Musterkasse' }],
    },
  },

  'ips-bundle': {
    preset: 'ips-2.0.0',
    profile: 'http://hl7.org/fhir/uv/ips/StructureDefinition/Bundle-uv-ips',
    expectedValid: true,
    description: 'Minimal IPS 2.0.0 document Bundle',
    resource: {
      resourceType: 'Bundle',
      id: 'example-ips',
      meta: {
        profile: ['http://hl7.org/fhir/uv/ips/StructureDefinition/Bundle-uv-ips'],
      },
      identifier: {
        system: 'urn:ietf:rfc:3986',
        value: 'urn:uuid:6c9d2f34-1b7c-4d2e-9a0b-111111111111',
      },
      type: 'document',
      timestamp: '2025-09-01T10:00:00Z',
      entry: [
        {
          fullUrl: 'urn:uuid:11111111-1111-4111-8111-111111111111',
          resource: {
            resourceType: 'Composition',
            id: 'comp-1',
            status: 'final',
            type: {
              coding: [{ system: 'http://loinc.org', code: '60591-5', display: 'Patient summary Document' }],
            },
            subject: { reference: 'urn:uuid:22222222-2222-4222-8222-222222222222' },
            date: '2025-09-01T10:00:00Z',
            author: [{ display: 'Dr. Example' }],
            title: 'Patient Summary',
            section: [
              {
                title: 'Allergies and Intolerances',
                code: { coding: [{ system: 'http://loinc.org', code: '48765-2' }] },
                text: { status: 'generated', div: '<div xmlns="http://www.w3.org/1999/xhtml">No known allergies</div>' },
              },
              {
                title: 'Medication List',
                code: { coding: [{ system: 'http://loinc.org', code: '10160-0' }] },
                text: { status: 'generated', div: '<div xmlns="http://www.w3.org/1999/xhtml">No known medications</div>' },
              },
              {
                title: 'Problem List',
                code: { coding: [{ system: 'http://loinc.org', code: '11450-4' }] },
                text: { status: 'generated', div: '<div xmlns="http://www.w3.org/1999/xhtml">No known problems</div>' },
              },
            ],
          },
        },
        {
          fullUrl: 'urn:uuid:22222222-2222-4222-8222-222222222222',
          resource: {
            resourceType: 'Patient',
            id: 'pat-1',
            name: [{ family: 'DeCarlo', given: ['Martha'] }],
            gender: 'female',
            birthDate: '1970-01-01',
          },
        },
      ],
    },
  },

  'sdc-qr': {
    preset: 'sdc-3.0.0',
    profile: 'http://hl7.org/fhir/uv/sdc/StructureDefinition/sdc-questionnaireresponse',
    expectedValid: true,
    description: 'Valid SDC 3.0.0 QuestionnaireResponse',
    resource: {
      resourceType: 'QuestionnaireResponse',
      id: 'example-sdc-qr',
      meta: {
        profile: ['http://hl7.org/fhir/uv/sdc/StructureDefinition/sdc-questionnaireresponse'],
      },
      questionnaire: 'http://example.org/Questionnaire/intake',
      status: 'completed',
      subject: { reference: 'Patient/example' },
      authored: '2025-09-01T10:00:00Z',
      item: [{
        linkId: 'q1',
        text: 'Smoking status',
        answer: [{ valueString: 'Never smoker' }],
      }],
    },
  },

  'mcode-patient': {
    preset: 'mcode-4.0.0',
    profile: 'http://hl7.org/fhir/us/mcode/StructureDefinition/mcode-cancer-patient',
    expectedValid: true,
    description: 'Valid mCODE 4.0.0 Cancer Patient',
    resource: {
      resourceType: 'Patient',
      id: 'example-mcode-patient',
      meta: {
        profile: ['http://hl7.org/fhir/us/mcode/StructureDefinition/mcode-cancer-patient'],
      },
      identifier: [{
        system: 'http://hospital.example.org/mrn',
        value: 'MCODE-001',
      }],
      name: [{ family: 'Anyperson', given: ['Eve'] }],
      gender: 'female',
      birthDate: '1965-04-10',
    },
  },
};
